//! Local OpenAPI 3.0 / 3.1 and Swagger 2.0 (JSON & YAML) importer (R12).
//!
//! Importing is a pure local transformation over text or a local file:
//! external/remote `$ref` URLs and `externalValue` links are never fetched
//! over the network and are instead surfaced as structured [`ImportWarning`]s.
//! Invalid documents or collection name conflicts fail before any workspace
//! file is modified.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Number, Value};
use yaml_rust2::{Yaml, YamlLoader};

use crate::error::{KitepostError, Result};
pub use crate::import_postman::{ImportWarning, ImportedCollection};
use crate::model::{
    ApiKeyLocation, Auth, Collection, Folder, FormPart, HttpMethod, Item, Param, Request,
    RequestBody, Variable,
};
use crate::store::{validate_collection, Workspace};

const MAX_YAML_DEPTH: usize = 64;
const MAX_REF_DEPTH: usize = 16;
const MAX_SCHEMA_DEPTH: usize = 8;

/// How imported OpenAPI operations are organised into folders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenApiGrouping {
    /// Group endpoints into folders by their first OpenAPI tag (default).
    /// Endpoints without tags are placed at the collection root.
    #[default]
    Tags,
    /// Group endpoints into nested folders matching their static URL path
    /// segments (skipping `{param}` segments).
    Path,
}

/// Options controlling OpenAPI / Swagger import.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct OpenApiImportOptions {
    #[serde(default)]
    pub grouping: OpenApiGrouping,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SpecVersion {
    OpenApi3,
    Swagger2,
}

#[derive(Debug, Clone)]
enum ParsedScheme {
    Supported(Auth),
    Unsupported(String),
}

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

/// Parse a local OpenAPI 3.0/3.1 or Swagger 2.0 document (JSON or YAML) into a
/// Kitepost [`Collection`] and structured [`ImportWarning`] list.
pub fn import_openapi_text(
    text: &str,
    options: OpenApiImportOptions,
) -> Result<ImportedCollection> {
    let mut warnings = Vec::new();
    let root = parse_document_value(text, &mut warnings)?;
    import_openapi_value(&root, options, warnings)
}

/// Read and parse a local OpenAPI 3.0/3.1 or Swagger 2.0 file (JSON or YAML).
pub fn import_openapi_file(
    path: impl AsRef<Path>,
    options: OpenApiImportOptions,
) -> Result<ImportedCollection> {
    let path = path.as_ref();
    let text = fs::read_to_string(path).map_err(|err| {
        let mut error = KitepostError::from(err);
        if error.path.is_none() {
            error.path = Some(path.display().to_string());
        }
        error
    })?;
    import_openapi_text(&text, options)
}

/// Parse an OpenAPI/Swagger text document and persist the resulting collection
/// into `workspace`.
///
/// Parsing and validation complete before anything is written; corrupt
/// documents and collection name conflicts leave existing workspace files
/// untouched.
pub fn import_openapi_into_workspace(
    workspace: &mut Workspace,
    text: &str,
    options: OpenApiImportOptions,
) -> Result<ImportedCollection> {
    let imported = import_openapi_text(text, options)?;
    workspace.save_collection(imported.collection.clone())?;
    Ok(imported)
}

/// Read a local OpenAPI/Swagger file and persist the resulting collection into
/// `workspace` atomically.
pub fn import_openapi_file_into_workspace(
    workspace: &mut Workspace,
    path: impl AsRef<Path>,
    options: OpenApiImportOptions,
) -> Result<ImportedCollection> {
    let imported = import_openapi_file(path, options)?;
    workspace.save_collection(imported.collection.clone())?;
    Ok(imported)
}

// ---------------------------------------------------------------------------
// JSON & YAML parsing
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

fn parse_document_value(text: &str, warnings: &mut Vec<ImportWarning>) -> Result<Value> {
    let trimmed = text.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return Err(corrupt("$", "OpenAPI 文档为空"));
    }

    if trimmed.starts_with('{') {
        match serde_json::from_str::<Value>(trimmed) {
            Ok(value) => return Ok(value),
            Err(json_err) => {
                // Allow valid YAML flow mappings that start with `{`, but
                // report the JSON error if YAML also rejects the input.
                match YamlLoader::load_from_str(trimmed) {
                    Ok(docs) if !docs.is_empty() => {
                        if docs.len() > 1 {
                            push_warning(warnings, "$", "检测到多个 YAML 文档，仅导入第一个文档");
                        }
                        return yaml_to_json(&docs[0], 0);
                    }
                    _ => {
                        return Err(corrupt("$", format!("解析 OpenAPI JSON 失败: {json_err}")));
                    }
                }
            }
        }
    }

    let docs = YamlLoader::load_from_str(trimmed)
        .map_err(|err| corrupt("$", format!("解析 OpenAPI YAML 失败: {err}")))?;
    if docs.is_empty() {
        return Err(corrupt("$", "OpenAPI YAML 文档为空"));
    }
    if docs.len() > 1 {
        push_warning(warnings, "$", "检测到多个 YAML 文档，仅导入第一个文档");
    }
    yaml_to_json(&docs[0], 0)
}

fn yaml_key_to_string(key: &Yaml) -> String {
    match key {
        Yaml::String(s) => s.clone(),
        Yaml::Integer(i) => i.to_string(),
        Yaml::Boolean(b) => b.to_string(),
        Yaml::Real(r) => r.clone(),
        Yaml::Null => "null".to_string(),
        other => format!("{other:?}"),
    }
}

fn yaml_to_json(node: &Yaml, depth: usize) -> Result<Value> {
    if depth > MAX_YAML_DEPTH {
        return Err(corrupt("$", "YAML 嵌套层级过深，已拒绝解析"));
    }
    match node {
        Yaml::Null => Ok(Value::Null),
        Yaml::Boolean(b) => Ok(Value::Bool(*b)),
        Yaml::Integer(i) => Ok(Value::Number(Number::from(*i))),
        Yaml::Real(raw) => match raw.parse::<f64>().ok().and_then(Number::from_f64) {
            Some(num) => Ok(Value::Number(num)),
            None => Ok(Value::String(raw.clone())),
        },
        Yaml::String(s) => Ok(Value::String(s.clone())),
        Yaml::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(yaml_to_json(item, depth + 1)?);
            }
            Ok(Value::Array(out))
        }
        Yaml::Hash(map) => {
            let mut out = Map::with_capacity(map.len());
            for (k, v) in map {
                out.insert(yaml_key_to_string(k), yaml_to_json(v, depth + 1)?);
            }
            Ok(Value::Object(out))
        }
        Yaml::Alias(_) | Yaml::BadValue => Err(corrupt("$", "YAML 包含无效或未解析的节点")),
    }
}

// ---------------------------------------------------------------------------
// Local $ref resolution (strictly offline, local JSON Pointer only)
// ---------------------------------------------------------------------------

fn resolve_json_pointer<'a>(root: &'a Value, pointer: &str) -> Option<&'a Value> {
    let rest = pointer.strip_prefix('#')?;
    if rest.is_empty() {
        return Some(root);
    }
    let rest = rest.strip_prefix('/')?;
    let mut current = root;
    for raw_segment in rest.split('/') {
        let decoded = percent_encoding::percent_decode_str(raw_segment)
            .decode_utf8_lossy()
            .into_owned();
        let segment = decoded.replace("~1", "/").replace("~0", "~");
        match current {
            Value::Object(map) => {
                current = map.get(&segment)?;
            }
            Value::Array(items) => {
                let index = segment.parse::<usize>().ok()?;
                current = items.get(index)?;
            }
            _ => return None,
        }
    }
    Some(current)
}

fn resolve_local_ref<'a>(
    root: &'a Value,
    node: &'a Value,
    path: &str,
    warnings: &mut Vec<ImportWarning>,
) -> Option<&'a Value> {
    let mut visited = HashSet::new();
    resolve_local_ref_inner(root, node, path, &mut visited, 0, warnings)
}

fn resolve_local_ref_inner<'a>(
    root: &'a Value,
    node: &'a Value,
    path: &str,
    visited: &mut HashSet<String>,
    depth: usize,
    warnings: &mut Vec<ImportWarning>,
) -> Option<&'a Value> {
    if depth > MAX_REF_DEPTH {
        push_warning(warnings, path, "本地 $ref 嵌套层数过多，已停止展开");
        return None;
    }
    let Some(obj) = node.as_object() else {
        return Some(node);
    };
    let Some(ref_val) = obj.get("$ref") else {
        return Some(node);
    };
    let Some(ref_str) = ref_val.as_str() else {
        push_warning(warnings, format!("{path}.$ref"), "$ref 不是字符串，已忽略");
        return None;
    };
    if !ref_str.starts_with("#/") && ref_str != "#" {
        push_warning(
            warnings,
            format!("{path}.$ref"),
            format!("不支持外部或远程 $ref（{ref_str}），已跳过且不发起网络请求"),
        );
        return None;
    }
    if !visited.insert(ref_str.to_string()) {
        return None;
    }
    let Some(target) = resolve_json_pointer(root, ref_str) else {
        push_warning(
            warnings,
            format!("{path}.$ref"),
            format!("找不到本地 $ref 目标: {ref_str}"),
        );
        return None;
    };
    resolve_local_ref_inner(root, target, path, visited, depth + 1, warnings)
}

// ---------------------------------------------------------------------------
// Core OpenAPI / Swagger importer
// ---------------------------------------------------------------------------

fn detect_version(
    root: &Map<String, Value>,
    warnings: &mut Vec<ImportWarning>,
) -> Result<SpecVersion> {
    let has_openapi = root.contains_key("openapi");
    let has_swagger = root.contains_key("swagger");
    if has_openapi && has_swagger {
        return Err(corrupt("$", "文档同时包含 openapi 与 swagger 版本字段"));
    }
    if let Some(value) = root.get("openapi") {
        let ver_owned = match value {
            Value::String(s) => s.trim().to_string(),
            Value::Number(n) => {
                let s = n.to_string();
                if s == "3.0" || s == "3.1" {
                    push_warning(
                        warnings,
                        "openapi",
                        "openapi 版本字段建议使用字符串（如 \"3.0.3\"），已按数值兼容解析",
                    );
                    s
                } else {
                    return Err(corrupt("openapi", "openapi 版本字段必须为字符串"));
                }
            }
            _ => return Err(corrupt("openapi", "openapi 版本字段必须为字符串")),
        };
        let ver = ver_owned.as_str();
        if ver == "3.0" || ver.starts_with("3.0.") || ver == "3.1" || ver.starts_with("3.1.") {
            return Ok(SpecVersion::OpenApi3);
        }
        return Err(KitepostError::unsupported(format!(
            "不支持的 OpenAPI 版本 {ver}（仅支持 3.0.x 与 3.1.x）"
        )));
    }
    if let Some(value) = root.get("swagger") {
        let ver_owned = match value {
            Value::String(s) => s.trim().to_string(),
            Value::Number(n) if n.as_f64() == Some(2.0) => {
                push_warning(
                    warnings,
                    "swagger",
                    "swagger 版本字段建议使用字符串 \"2.0\"，已按数值兼容解析",
                );
                "2.0".to_string()
            }
            _ => return Err(corrupt("swagger", "swagger 版本字段必须为字符串")),
        };
        if ver_owned == "2.0" {
            return Ok(SpecVersion::Swagger2);
        }
        return Err(KitepostError::unsupported(format!(
            "不支持的 Swagger 版本 {ver_owned}（仅支持 2.0）"
        )));
    }
    Err(corrupt(
        "$",
        "无法识别的 OpenAPI / Swagger 文档：缺少 openapi 或 swagger 版本字段",
    ))
}

fn sanitize_var_name(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            out.push(ch);
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        "authToken".to_string()
    } else {
        trimmed.to_string()
    }
}

fn expand_server_url(server: &Map<String, Value>) -> Option<String> {
    let raw_url = server.get("url")?.as_str()?.trim();
    if raw_url.is_empty() {
        return None;
    }
    let mut url = raw_url.to_string();
    if let Some(vars) = server.get("variables").and_then(Value::as_object) {
        for (name, def) in vars {
            let placeholder = format!("{{{name}}}");
            let replacement = def
                .as_object()
                .and_then(|obj| obj.get("default"))
                .and_then(Value::as_str)
                .filter(|v| !v.is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("{{{{{name}}}}}"));
            url = url.replace(&placeholder, &replacement);
        }
    }
    let normalized = normalize_base_url(&url);
    Some(normalized)
}

fn normalize_base_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed == "/" {
        String::new()
    } else {
        trimmed.trim_end_matches('/').to_string()
    }
}

fn extract_base_url(
    root: &Map<String, Value>,
    version: SpecVersion,
    warnings: &mut Vec<ImportWarning>,
) -> String {
    match version {
        SpecVersion::OpenApi3 => {
            if let Some(servers) = root.get("servers").and_then(Value::as_array) {
                for (index, entry) in servers.iter().enumerate() {
                    if let Some(server_obj) = entry.as_object() {
                        if let Some(url) = expand_server_url(server_obj) {
                            return url;
                        }
                    } else {
                        push_warning(
                            warnings,
                            format!("servers[{index}]"),
                            "server 条目不是对象，已忽略",
                        );
                    }
                }
            }
            push_warning(
                warnings,
                "servers",
                "未定义 servers[0].url，已创建空的 baseUrl 变量供后续配置",
            );
            String::new()
        }
        SpecVersion::Swagger2 => {
            let host = root
                .get("host")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            let base_path_raw = root
                .get("basePath")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            let base_path = if base_path_raw.is_empty() || base_path_raw == "/" {
                String::new()
            } else if base_path_raw.starts_with('/') {
                base_path_raw.trim_end_matches('/').to_string()
            } else {
                format!("/{}", base_path_raw.trim_end_matches('/'))
            };

            let mut scheme: Option<&str> = None;
            if let Some(schemes) = root.get("schemes").and_then(Value::as_array) {
                let mut first_http: Option<&str> = None;
                for (index, entry) in schemes.iter().enumerate() {
                    let Some(s) = entry.as_str() else {
                        continue;
                    };
                    if s.eq_ignore_ascii_case("https") {
                        scheme = Some("https");
                    } else if s.eq_ignore_ascii_case("http") {
                        if first_http.is_none() {
                            first_http = Some("http");
                        }
                    } else {
                        push_warning(
                            warnings,
                            format!("schemes[{index}]"),
                            format!("不支持非 HTTP 协议 {s}，已忽略"),
                        );
                    }
                }
                if scheme.is_none() {
                    scheme = first_http;
                }
            }

            if !host.is_empty() {
                let chosen = scheme.unwrap_or("https");
                format!("{chosen}://{host}{base_path}")
            } else if !base_path.is_empty() {
                push_warning(
                    warnings,
                    "host",
                    "Swagger 2.0 缺少 host，已仅使用 basePath 初始化 baseUrl",
                );
                base_path
            } else {
                push_warning(
                    warnings,
                    "host",
                    "Swagger 2.0 未定义 host 与 basePath，已创建空的 baseUrl 变量供后续配置",
                );
                String::new()
            }
        }
    }
}

fn parse_security_schemes(
    root: &Value,
    root_obj: &Map<String, Value>,
    version: SpecVersion,
    warnings: &mut Vec<ImportWarning>,
) -> BTreeMap<String, ParsedScheme> {
    let (schemes_obj, base_path) = match version {
        SpecVersion::OpenApi3 => (
            root_obj
                .get("components")
                .and_then(Value::as_object)
                .and_then(|c| c.get("securitySchemes"))
                .and_then(Value::as_object),
            "components.securitySchemes",
        ),
        SpecVersion::Swagger2 => (
            root_obj
                .get("securityDefinitions")
                .and_then(Value::as_object),
            "securityDefinitions",
        ),
    };

    let mut parsed = BTreeMap::new();
    let Some(schemes_obj) = schemes_obj else {
        return parsed;
    };

    for (name, raw_scheme) in schemes_obj {
        let scheme_path = format!("{base_path}.{name}");
        let Some(resolved) = resolve_local_ref(root, raw_scheme, &scheme_path, warnings) else {
            parsed.insert(
                name.clone(),
                ParsedScheme::Unsupported("无法解析安全方案引用".to_string()),
            );
            continue;
        };
        let Some(obj) = resolved.as_object() else {
            let reason = "安全方案定义不是对象".to_string();
            push_warning(warnings, &scheme_path, reason.clone());
            parsed.insert(name.clone(), ParsedScheme::Unsupported(reason));
            continue;
        };
        let scheme_type = obj.get("type").and_then(Value::as_str).unwrap_or("").trim();
        let var_name = sanitize_var_name(name);

        let entry = match (version, scheme_type) {
            (SpecVersion::OpenApi3, "http") => {
                let http_scheme = obj
                    .get("scheme")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase();
                match http_scheme.as_str() {
                    "bearer" => ParsedScheme::Supported(Auth::Bearer {
                        token: format!("{{{{{var_name}}}}}"),
                    }),
                    "basic" => ParsedScheme::Supported(Auth::Basic {
                        username: format!("{{{{{var_name}_username}}}}"),
                        password: format!("{{{{{var_name}_password}}}}"),
                    }),
                    other => {
                        let reason =
                            format!("不支持的 HTTP 鉴权方案 {other:?}（仅支持 basic 与 bearer）");
                        push_warning(warnings, &scheme_path, reason.clone());
                        ParsedScheme::Unsupported(reason)
                    }
                }
            }
            (SpecVersion::Swagger2, "basic") => ParsedScheme::Supported(Auth::Basic {
                username: format!("{{{{{var_name}_username}}}}"),
                password: format!("{{{{{var_name}_password}}}}"),
            }),
            (_, "apiKey") => {
                let key_name = obj.get("name").and_then(Value::as_str).unwrap_or("").trim();
                let location = obj
                    .get("in")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase();
                if key_name.is_empty() {
                    let reason = "apiKey 安全方案缺少 name 字段".to_string();
                    push_warning(warnings, &scheme_path, reason.clone());
                    ParsedScheme::Unsupported(reason)
                } else {
                    match location.as_str() {
                        "header" => ParsedScheme::Supported(Auth::ApiKey {
                            location: ApiKeyLocation::Header,
                            key: key_name.to_string(),
                            value: format!("{{{{{var_name}}}}}"),
                        }),
                        "query" => ParsedScheme::Supported(Auth::ApiKey {
                            location: ApiKeyLocation::Query,
                            key: key_name.to_string(),
                            value: format!("{{{{{var_name}}}}}"),
                        }),
                        "cookie" => {
                            let reason =
                                "不支持将 apiKey 放置于 cookie 中（仅支持 header 与 query）"
                                    .to_string();
                            push_warning(warnings, &scheme_path, reason.clone());
                            ParsedScheme::Unsupported(reason)
                        }
                        other => {
                            let reason = format!("不支持的 apiKey 位置 {other:?}");
                            push_warning(warnings, &scheme_path, reason.clone());
                            ParsedScheme::Unsupported(reason)
                        }
                    }
                }
            }
            (_, "oauth2") => {
                let reason = "不支持 OAuth2 鉴权流程自动映射，请导入后手动配置鉴权".to_string();
                push_warning(warnings, &scheme_path, reason.clone());
                ParsedScheme::Unsupported(reason)
            }
            (_, "openIdConnect") => {
                let reason = "不支持 OpenID Connect 鉴权自动映射，请导入后手动配置鉴权".to_string();
                push_warning(warnings, &scheme_path, reason.clone());
                ParsedScheme::Unsupported(reason)
            }
            (_, "mutualTLS") => {
                let reason = "不支持 mutualTLS 客户端证书鉴权自动映射".to_string();
                push_warning(warnings, &scheme_path, reason.clone());
                ParsedScheme::Unsupported(reason)
            }
            (_, other) => {
                let reason = format!("不支持的安全方案类型 {other:?}");
                push_warning(warnings, &scheme_path, reason.clone());
                ParsedScheme::Unsupported(reason)
            }
        };
        parsed.insert(name.clone(), entry);
    }

    parsed
}

fn resolve_security_requirement(
    security_val: Option<&Value>,
    is_operation: bool,
    schemes: &BTreeMap<String, ParsedScheme>,
    path: &str,
    warnings: &mut Vec<ImportWarning>,
) -> Auth {
    let Some(val) = security_val else {
        return if is_operation {
            Auth::Inherit
        } else {
            Auth::None
        };
    };
    let Some(arr) = val.as_array() else {
        push_warning(warnings, path, "security 字段不是数组，已忽略");
        return if is_operation {
            Auth::Inherit
        } else {
            Auth::None
        };
    };
    if arr.is_empty() {
        return Auth::None;
    }

    let mut chosen: Option<Auth> = None;
    let mut saw_anonymous = false;

    for (index, item) in arr.iter().enumerate() {
        let Some(obj) = item.as_object() else {
            push_warning(
                warnings,
                format!("{path}[{index}]"),
                "security 条目不是对象，已忽略",
            );
            continue;
        };
        if obj.is_empty() {
            saw_anonymous = true;
            continue;
        }
        if obj.len() > 1 {
            push_warning(
                warnings,
                format!("{path}[{index}]"),
                "不支持多方案组合鉴权（AND），将仅映射首个受支持的鉴权方案",
            );
        }
        for scheme_name in obj.keys() {
            match schemes.get(scheme_name) {
                Some(ParsedScheme::Supported(auth)) => {
                    if chosen.is_none() {
                        chosen = Some(auth.clone());
                    }
                }
                Some(ParsedScheme::Unsupported(reason)) => {
                    push_warning(
                        warnings,
                        format!("{path}[{index}].{scheme_name}"),
                        format!("引用的鉴权方案不受支持：{reason}"),
                    );
                }
                None => {
                    push_warning(
                        warnings,
                        format!("{path}[{index}].{scheme_name}"),
                        format!("引用了未定义的鉴权方案 {scheme_name}"),
                    );
                }
            }
        }
    }

    if let Some(auth) = chosen {
        auth
    } else if saw_anonymous {
        Auth::None
    } else {
        // Explicit operation-level `security` overrides collection-level auth
        // even when its schemes are unsupported, so never silently fall back to
        // inheriting a different scheme.
        Auth::None
    }
}

// ---------------------------------------------------------------------------
// Schema & example synthesis
// ---------------------------------------------------------------------------

fn value_to_scalar_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

fn extract_examples_map_first<'a>(
    root: &'a Value,
    examples: &'a Map<String, Value>,
    path: &str,
    warnings: &mut Vec<ImportWarning>,
) -> Option<&'a Value> {
    for (name, raw_example) in examples {
        let ex_path = format!("{path}.{name}");
        let Some(resolved) = resolve_local_ref(root, raw_example, &ex_path, warnings) else {
            continue;
        };
        let Some(obj) = resolved.as_object() else {
            continue;
        };
        if let Some(value) = obj.get("value") {
            return Some(value);
        }
        if obj.contains_key("externalValue") {
            push_warning(
                warnings,
                format!("{ex_path}.externalValue"),
                "不支持加载远程 externalValue 示例，已跳过且不发起网络请求",
            );
        }
    }
    None
}

fn synthesize_schema_example(
    root: &Value,
    schema: &Value,
    path: &str,
    visited_refs: &mut HashSet<String>,
    depth: usize,
    warnings: &mut Vec<ImportWarning>,
) -> Value {
    if depth > MAX_SCHEMA_DEPTH {
        return Value::Object(Map::new());
    }

    // OpenAPI 3.1 allows sibling `example` / `examples` / `default` alongside `$ref`.
    if let Some(obj) = schema.as_object() {
        if let Some(example) = obj.get("example") {
            return example.clone();
        }
        if let Some(examples) = obj.get("examples").and_then(Value::as_array) {
            if let Some(first) = examples.first() {
                return first.clone();
            }
        }
        if let Some(default_val) = obj.get("default") {
            return default_val.clone();
        }
        if let Some(ref_str) = obj.get("$ref").and_then(Value::as_str) {
            if !ref_str.starts_with("#/") && ref_str != "#" {
                push_warning(
                    warnings,
                    format!("{path}.$ref"),
                    format!("不支持外部或远程 $ref（{ref_str}），已跳过且不发起网络请求"),
                );
                return Value::Object(Map::new());
            }
            if !visited_refs.insert(ref_str.to_string()) {
                return Value::Object(Map::new());
            }
            let result = match resolve_json_pointer(root, ref_str) {
                Some(target) => {
                    synthesize_schema_example(root, target, path, visited_refs, depth + 1, warnings)
                }
                None => {
                    push_warning(
                        warnings,
                        format!("{path}.$ref"),
                        format!("找不到本地 $ref 目标: {ref_str}"),
                    );
                    Value::Object(Map::new())
                }
            };
            visited_refs.remove(ref_str);
            return result;
        }
    }

    let Some(obj) = schema.as_object() else {
        return Value::Null;
    };

    if let Some(const_val) = obj.get("const") {
        return const_val.clone();
    }
    if let Some(enum_vals) = obj.get("enum").and_then(Value::as_array) {
        if let Some(first) = enum_vals.first() {
            return first.clone();
        }
    }

    if let Some(all_of) = obj.get("allOf").and_then(Value::as_array) {
        let mut merged = Map::new();
        for (idx, sub) in all_of.iter().enumerate() {
            let sub_val = synthesize_schema_example(
                root,
                sub,
                &format!("{path}.allOf[{idx}]"),
                visited_refs,
                depth + 1,
                warnings,
            );
            if let Value::Object(sub_map) = sub_val {
                for (k, v) in sub_map {
                    merged.insert(k, v);
                }
            }
        }
        if !merged.is_empty() {
            return Value::Object(merged);
        }
    }

    for composite_key in ["oneOf", "anyOf"] {
        if let Some(variants) = obj.get(composite_key).and_then(Value::as_array) {
            for (idx, variant) in variants.iter().enumerate() {
                if variant.get("type").and_then(Value::as_str) == Some("null") {
                    continue;
                }
                return synthesize_schema_example(
                    root,
                    variant,
                    &format!("{path}.{composite_key}[{idx}]"),
                    visited_refs,
                    depth + 1,
                    warnings,
                );
            }
        }
    }

    let schema_type = match obj.get("type") {
        Some(Value::String(t)) => Some(t.as_str()),
        Some(Value::Array(types)) => types
            .iter()
            .filter_map(Value::as_str)
            .find(|t| *t != "null")
            .or_else(|| types.first().and_then(Value::as_str)),
        _ => {
            if obj.contains_key("properties") {
                Some("object")
            } else if obj.contains_key("items") || obj.contains_key("prefixItems") {
                Some("array")
            } else {
                None
            }
        }
    };

    match schema_type {
        Some("object") => {
            let mut out = Map::new();
            if let Some(props) = obj.get("properties").and_then(Value::as_object) {
                for (prop_name, prop_schema) in props {
                    let prop_val = synthesize_schema_example(
                        root,
                        prop_schema,
                        &format!("{path}.properties.{prop_name}"),
                        visited_refs,
                        depth + 1,
                        warnings,
                    );
                    out.insert(prop_name.clone(), prop_val);
                }
            }
            Value::Object(out)
        }
        Some("array") => {
            if let Some(items) = obj.get("items") {
                let item_val = synthesize_schema_example(
                    root,
                    items,
                    &format!("{path}.items"),
                    visited_refs,
                    depth + 1,
                    warnings,
                );
                Value::Array(vec![item_val])
            } else if let Some(prefix) = obj.get("prefixItems").and_then(Value::as_array) {
                let mut out = Vec::new();
                for (idx, item) in prefix.iter().enumerate() {
                    out.push(synthesize_schema_example(
                        root,
                        item,
                        &format!("{path}.prefixItems[{idx}]"),
                        visited_refs,
                        depth + 1,
                        warnings,
                    ));
                }
                Value::Array(out)
            } else {
                Value::Array(Vec::new())
            }
        }
        Some("string") => {
            let sample = match obj.get("format").and_then(Value::as_str) {
                Some("email") => "user@example.com",
                Some("uuid") => "00000000-0000-0000-0000-000000000000",
                Some("date") => "2027-01-01",
                Some("date-time") => "2027-01-01T00:00:00Z",
                Some("uri") | Some("url") => "https://example.com",
                Some("binary") => "<binary>",
                _ => "string",
            };
            Value::String(sample.to_string())
        }
        Some("integer") => {
            if let Some(min) = obj.get("minimum").and_then(Value::as_i64) {
                Value::Number(Number::from(min))
            } else {
                Value::Number(Number::from(0))
            }
        }
        Some("number") => {
            if let Some(min) = obj.get("minimum").and_then(Value::as_f64) {
                Number::from_f64(min)
                    .map(Value::Number)
                    .unwrap_or_else(|| Value::Number(Number::from(0)))
            } else {
                Value::Number(Number::from(0))
            }
        }
        Some("boolean") => Value::Bool(false),
        Some("null") => Value::Null,
        _ => Value::Object(Map::new()),
    }
}

fn schema_is_binary(
    root: &Value,
    schema: &Value,
    warnings: &mut Vec<ImportWarning>,
    path: &str,
) -> bool {
    let Some(resolved) = resolve_local_ref(root, schema, path, warnings) else {
        return false;
    };
    let Some(obj) = resolved.as_object() else {
        return false;
    };
    matches!(
        obj.get("format").and_then(Value::as_str),
        Some("binary") | Some("byte")
    ) || obj.contains_key("contentMediaType")
}

fn extract_param_value(
    root: &Value,
    param_obj: &Map<String, Value>,
    path: &str,
    warnings: &mut Vec<ImportWarning>,
) -> (String, bool) {
    if let Some(example) = param_obj.get("example") {
        return (value_to_scalar_string(example), true);
    }
    if let Some(examples) = param_obj.get("examples").and_then(Value::as_object) {
        if let Some(val) =
            extract_examples_map_first(root, examples, &format!("{path}.examples"), warnings)
        {
            return (value_to_scalar_string(val), true);
        }
    }
    if let Some(default_val) = param_obj.get("default") {
        return (value_to_scalar_string(default_val), true);
    }
    if let Some(enum_vals) = param_obj.get("enum").and_then(Value::as_array) {
        if let Some(first) = enum_vals.first() {
            return (value_to_scalar_string(first), true);
        }
    }
    if let Some(schema) = param_obj.get("schema") {
        if let Some(resolved) = resolve_local_ref(root, schema, &format!("{path}.schema"), warnings)
        {
            if let Some(s_obj) = resolved.as_object() {
                if let Some(ex) = s_obj.get("example") {
                    return (value_to_scalar_string(ex), true);
                }
                if let Some(exs) = s_obj.get("examples").and_then(Value::as_array) {
                    if let Some(first) = exs.first() {
                        return (value_to_scalar_string(first), true);
                    }
                }
                if let Some(def) = s_obj.get("default") {
                    return (value_to_scalar_string(def), true);
                }
                if let Some(const_v) = s_obj.get("const") {
                    return (value_to_scalar_string(const_v), true);
                }
                if let Some(enum_v) = s_obj.get("enum").and_then(Value::as_array) {
                    if let Some(first) = enum_v.first() {
                        return (value_to_scalar_string(first), true);
                    }
                }
            }
        }
    }
    (String::new(), false)
}

// ---------------------------------------------------------------------------
// Request body builders (OAS 3 & Swagger 2)
// ---------------------------------------------------------------------------

fn is_json_media_type(media: &str) -> bool {
    let base = media.split(';').next().unwrap_or("").trim();
    base.eq_ignore_ascii_case("application/json") || base.to_ascii_lowercase().ends_with("+json")
}

fn is_text_or_xml_media_type(media: &str) -> bool {
    let base = media
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    base.starts_with("text/")
        || base == "application/xml"
        || base.ends_with("+xml")
        || base == "application/javascript"
}

fn media_priority(media: &str) -> u8 {
    let base = media
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if is_json_media_type(&base) {
        0
    } else if base == "application/x-www-form-urlencoded" {
        1
    } else if base == "multipart/form-data" {
        2
    } else if is_text_or_xml_media_type(&base) {
        3
    } else if base == "application/octet-stream" {
        4
    } else {
        5
    }
}

fn build_oas3_request_body(
    root: &Value,
    raw_body: &Value,
    path: &str,
    warnings: &mut Vec<ImportWarning>,
) -> RequestBody {
    let Some(resolved) = resolve_local_ref(root, raw_body, path, warnings) else {
        return RequestBody::None;
    };
    let Some(body_obj) = resolved.as_object() else {
        push_warning(warnings, path, "requestBody 不是对象，已忽略");
        return RequestBody::None;
    };
    let Some(content) = body_obj.get("content").and_then(Value::as_object) else {
        return RequestBody::None;
    };
    if content.is_empty() {
        return RequestBody::None;
    }

    let mut media_entries: Vec<(&String, &Value)> = content.iter().collect();
    media_entries.sort_by_key(|(media, _)| (media_priority(media), (*media).clone()));

    let (media_type, media_val) = media_entries[0];
    let media_path = format!("{path}.content.{media_type}");
    let Some(media_obj) = media_val.as_object() else {
        return RequestBody::None;
    };
    let base_media = media_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();

    let explicit_example = media_obj.get("example").cloned().or_else(|| {
        media_obj
            .get("examples")
            .and_then(Value::as_object)
            .and_then(|examples| {
                extract_examples_map_first(
                    root,
                    examples,
                    &format!("{media_path}.examples"),
                    warnings,
                )
                .cloned()
            })
    });

    let schema = media_obj.get("schema");

    if base_media == "application/x-www-form-urlencoded" {
        let sample = explicit_example.or_else(|| {
            schema.map(|s| {
                let mut visited = HashSet::new();
                synthesize_schema_example(
                    root,
                    s,
                    &format!("{media_path}.schema"),
                    &mut visited,
                    0,
                    warnings,
                )
            })
        });
        let mut params = Vec::new();
        if let Some(Value::Object(map)) = sample {
            for (k, v) in map {
                params.push(Param::new(k, value_to_scalar_string(&v)));
            }
        }
        return RequestBody::UrlEncoded { params };
    }

    if base_media == "multipart/form-data" {
        let mut parts = Vec::new();
        if let Some(schema_val) = schema {
            if let Some(resolved_schema) =
                resolve_local_ref(root, schema_val, &format!("{media_path}.schema"), warnings)
            {
                if let Some(props) = resolved_schema
                    .as_object()
                    .and_then(|obj| obj.get("properties"))
                    .and_then(Value::as_object)
                {
                    for (prop_name, prop_schema) in props {
                        let prop_path = format!("{media_path}.schema.properties.{prop_name}");
                        if schema_is_binary(root, prop_schema, warnings, &prop_path) {
                            parts.push(FormPart::file(prop_name.clone(), String::new()));
                        } else {
                            let mut visited = HashSet::new();
                            let val = synthesize_schema_example(
                                root,
                                prop_schema,
                                &prop_path,
                                &mut visited,
                                0,
                                warnings,
                            );
                            parts.push(FormPart::field(
                                prop_name.clone(),
                                value_to_scalar_string(&val),
                            ));
                        }
                    }
                }
            }
        } else if let Some(Value::Object(map)) = explicit_example {
            for (k, v) in map {
                parts.push(FormPart::field(k, value_to_scalar_string(&v)));
            }
        }
        return RequestBody::Multipart { parts };
    }

    if base_media == "application/octet-stream"
        || schema
            .map(|s| schema_is_binary(root, s, warnings, &format!("{media_path}.schema")))
            .unwrap_or(false)
    {
        return RequestBody::Binary {
            path: String::new(),
            content_type: Some(media_type.clone()),
        };
    }

    if is_json_media_type(media_type) {
        let sample = explicit_example
            .or_else(|| {
                schema.map(|s| {
                    let mut visited = HashSet::new();
                    synthesize_schema_example(
                        root,
                        s,
                        &format!("{media_path}.schema"),
                        &mut visited,
                        0,
                        warnings,
                    )
                })
            })
            .unwrap_or_else(|| Value::Object(Map::new()));
        let text = match sample {
            Value::String(raw_json_str)
                if raw_json_str.trim().starts_with('{') || raw_json_str.trim().starts_with('[') =>
            {
                raw_json_str
            }
            other => serde_json::to_string_pretty(&other).unwrap_or_else(|_| "{}".to_string()),
        };
        return RequestBody::Raw {
            content_type: media_type.clone(),
            text,
        };
    }

    let text = match explicit_example {
        Some(Value::String(s)) => s,
        Some(other) => serde_json::to_string_pretty(&other).unwrap_or_default(),
        None => match schema {
            Some(s) => {
                let mut visited = HashSet::new();
                let val = synthesize_schema_example(
                    root,
                    s,
                    &format!("{media_path}.schema"),
                    &mut visited,
                    0,
                    warnings,
                );
                match val {
                    Value::String(s) => s,
                    other => serde_json::to_string_pretty(&other).unwrap_or_default(),
                }
            }
            None => String::new(),
        },
    };
    RequestBody::Raw {
        content_type: media_type.clone(),
        text,
    }
}

fn build_swagger2_body(
    root: &Value,
    body_param: Option<(&Map<String, Value>, String)>,
    form_params: &[(&Map<String, Value>, String)],
    consumes: &[String],
    warnings: &mut Vec<ImportWarning>,
) -> RequestBody {
    if !form_params.is_empty() {
        let is_multipart = consumes.iter().any(|ct| {
            ct.split(';')
                .next()
                .unwrap_or("")
                .trim()
                .eq_ignore_ascii_case("multipart/form-data")
        }) || form_params.iter().any(|(obj, _)| {
            obj.get("type")
                .and_then(Value::as_str)
                .map(|t| t.eq_ignore_ascii_case("file"))
                .unwrap_or(false)
        });

        if is_multipart {
            let mut parts = Vec::new();
            for (obj, param_path) in form_params {
                let name = obj.get("name").and_then(Value::as_str).unwrap_or("").trim();
                if name.is_empty() {
                    continue;
                }
                let is_file = obj
                    .get("type")
                    .and_then(Value::as_str)
                    .map(|t| t.eq_ignore_ascii_case("file"))
                    .unwrap_or(false);
                if is_file {
                    parts.push(FormPart::file(name, String::new()));
                } else {
                    let (value, _) = extract_param_value(root, obj, param_path, warnings);
                    parts.push(FormPart::field(name, value));
                }
            }
            return RequestBody::Multipart { parts };
        }

        let mut params = Vec::new();
        for (obj, param_path) in form_params {
            let name = obj.get("name").and_then(Value::as_str).unwrap_or("").trim();
            if name.is_empty() {
                continue;
            }
            let required = obj
                .get("required")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let (value, has_explicit) = extract_param_value(root, obj, param_path, warnings);
            params.push(Param {
                key: name.to_string(),
                value,
                enabled: required || has_explicit,
                secret: false,
            });
        }
        return RequestBody::UrlEncoded { params };
    }

    if let Some((body_obj, param_path)) = body_param {
        let content_type = consumes
            .iter()
            .find(|ct| is_json_media_type(ct))
            .or_else(|| consumes.first())
            .cloned()
            .unwrap_or_else(|| "application/json".to_string());

        let sample = body_obj
            .get("example")
            .cloned()
            .or_else(|| {
                body_obj.get("schema").map(|s| {
                    let mut visited = HashSet::new();
                    synthesize_schema_example(
                        root,
                        s,
                        &format!("{param_path}.schema"),
                        &mut visited,
                        0,
                        warnings,
                    )
                })
            })
            .unwrap_or_else(|| Value::Object(Map::new()));

        let text = if is_json_media_type(&content_type) {
            serde_json::to_string_pretty(&sample).unwrap_or_else(|_| "{}".to_string())
        } else {
            match sample {
                Value::String(s) => s,
                other => serde_json::to_string_pretty(&other).unwrap_or_default(),
            }
        };
        return RequestBody::Raw { content_type, text };
    }

    RequestBody::None
}

// ---------------------------------------------------------------------------
// Path & folder grouping helpers
// ---------------------------------------------------------------------------

fn convert_path_templates(raw_path: &str) -> String {
    let mut out = String::with_capacity(raw_path.len() + 8);
    let mut chars = raw_path.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '{' {
            let mut param_name = String::new();
            let mut closed = false;
            for next in chars.by_ref() {
                if next == '}' {
                    closed = true;
                    break;
                }
                param_name.push(next);
            }
            if closed && !param_name.trim().is_empty() && !param_name.contains('{') {
                out.push_str("{{");
                out.push_str(param_name.trim());
                out.push_str("}}");
            } else {
                out.push('{');
                out.push_str(&param_name);
                if closed {
                    out.push('}');
                }
            }
        } else {
            out.push(ch);
        }
    }
    if out.is_empty() || out.starts_with('/') {
        out
    } else {
        format!("/{out}")
    }
}

fn static_path_folder_segments(raw_path: &str) -> Vec<String> {
    raw_path
        .split('/')
        .map(str::trim)
        .filter(|seg| !seg.is_empty() && !(seg.starts_with('{') && seg.ends_with('}')))
        .map(ToString::to_string)
        .collect()
}

fn insert_into_folder_path(
    items: &mut Vec<Item>,
    folder_names: &[String],
    tag_descriptions: &BTreeMap<String, String>,
    request: Request,
) {
    if folder_names.is_empty() {
        items.push(Item::Request(request));
        return;
    }

    let first = &folder_names[0];
    let existing_index = items.iter().position(|item| match item {
        Item::Folder(folder) => folder.name == *first,
        Item::Request(_) => false,
    });
    let folder_index = match existing_index {
        Some(idx) => idx,
        None => {
            let mut folder = Folder::new(first.clone());
            if folder_names.len() == 1 {
                if let Some(desc) = tag_descriptions.get(first) {
                    folder.description = Some(desc.clone());
                }
            }
            items.push(Item::Folder(folder));
            items.len() - 1
        }
    };

    if let Item::Folder(folder) = &mut items[folder_index] {
        insert_into_folder_path(
            &mut folder.items,
            &folder_names[1..],
            tag_descriptions,
            request,
        );
    }
}

fn collect_parameters<'a>(
    root: &'a Value,
    raw_params: Option<&'a Value>,
    path: &str,
    warnings: &mut Vec<ImportWarning>,
) -> Vec<(&'a Map<String, Value>, String)> {
    let mut out = Vec::new();
    let Some(arr) = raw_params.and_then(Value::as_array) else {
        return out;
    };
    for (index, item) in arr.iter().enumerate() {
        let item_path = format!("{path}[{index}]");
        let Some(resolved) = resolve_local_ref(root, item, &item_path, warnings) else {
            continue;
        };
        if let Some(obj) = resolved.as_object() {
            out.push((obj, item_path));
        } else {
            push_warning(warnings, item_path, "参数定义不是对象，已跳过");
        }
    }
    out
}

fn merge_parameters<'a>(
    path_params: Vec<(&'a Map<String, Value>, String)>,
    op_params: Vec<(&'a Map<String, Value>, String)>,
) -> Vec<(&'a Map<String, Value>, String)> {
    let mut merged: Vec<(&'a Map<String, Value>, String)> = Vec::new();
    for (obj, p) in path_params.into_iter().chain(op_params.into_iter()) {
        let key = (
            obj.get("in")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase(),
            obj.get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        );
        if let Some(existing) = merged.iter_mut().find(|(cur, _)| {
            cur.get("in")
                .and_then(Value::as_str)
                .unwrap_or("")
                .eq_ignore_ascii_case(&key.0)
                && cur.get("name").and_then(Value::as_str).unwrap_or("") == key.1
        }) {
            *existing = (obj, p);
        } else {
            merged.push((obj, p));
        }
    }
    merged
}

fn extract_consumes(obj: &Map<String, Value>) -> Option<Vec<String>> {
    let arr = obj.get("consumes")?.as_array()?;
    let list: Vec<String> = arr
        .iter()
        .filter_map(Value::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    Some(list)
}

fn import_openapi_value(
    root: &Value,
    options: OpenApiImportOptions,
    mut warnings: Vec<ImportWarning>,
) -> Result<ImportedCollection> {
    let Some(root_obj) = root.as_object() else {
        return Err(corrupt("$", "OpenAPI 文档顶层必须为对象"));
    };

    let version = detect_version(root_obj, &mut warnings)?;

    let Some(info_obj) = root_obj.get("info").and_then(Value::as_object) else {
        return Err(corrupt("info", "OpenAPI 文档缺少有效的 info 对象"));
    };
    let title = info_obj
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .ok_or_else(|| corrupt("info.title", "OpenAPI 文档缺少有效的 info.title"))?;

    let mut collection = Collection::new(title);
    collection.description = info_obj
        .get("description")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|d| !d.is_empty())
        .map(ToString::to_string);

    let base_url = extract_base_url(root_obj, version, &mut warnings);
    collection
        .variables
        .push(Variable::new("baseUrl", base_url));

    let mut tag_descriptions = BTreeMap::new();
    if let Some(tags) = root_obj.get("tags").and_then(Value::as_array) {
        for tag in tags {
            if let Some(tag_obj) = tag.as_object() {
                if let (Some(name), Some(desc)) = (
                    tag_obj.get("name").and_then(Value::as_str).map(str::trim),
                    tag_obj
                        .get("description")
                        .and_then(Value::as_str)
                        .map(str::trim),
                ) {
                    if !name.is_empty() && !desc.is_empty() {
                        tag_descriptions.insert(name.to_string(), desc.to_string());
                    }
                }
            }
        }
    }

    let security_schemes = parse_security_schemes(root, root_obj, version, &mut warnings);
    collection.auth = resolve_security_requirement(
        root_obj.get("security"),
        false,
        &security_schemes,
        "security",
        &mut warnings,
    );

    if let Some(webhooks) = root_obj.get("webhooks").and_then(Value::as_object) {
        if !webhooks.is_empty() {
            push_warning(
                &mut warnings,
                "webhooks",
                "不支持 OpenAPI webhooks 回调定义，已忽略",
            );
        }
    }

    let root_consumes = extract_consumes(root_obj).unwrap_or_default();

    let paths_obj = match root_obj.get("paths") {
        Some(Value::Object(map)) => map,
        Some(_) => return Err(corrupt("paths", "paths 字段必须为对象")),
        None => {
            if root_obj.contains_key("webhooks") {
                validate_collection(&collection)?;
                return Ok(ImportedCollection {
                    collection,
                    warnings,
                });
            }
            return Err(corrupt("paths", "OpenAPI 文档缺少 paths 对象"));
        }
    };

    const SUPPORTED_METHODS: [(&str, HttpMethod); 7] = [
        ("get", HttpMethod::Get),
        ("post", HttpMethod::Post),
        ("put", HttpMethod::Put),
        ("patch", HttpMethod::Patch),
        ("delete", HttpMethod::Delete),
        ("head", HttpMethod::Head),
        ("options", HttpMethod::Options),
    ];

    for (raw_path, raw_path_item) in paths_obj {
        let path_item_loc = format!("paths.{raw_path}");
        let Some(resolved_path_item) =
            resolve_local_ref(root, raw_path_item, &path_item_loc, &mut warnings)
        else {
            continue;
        };
        let Some(path_item_obj) = resolved_path_item.as_object() else {
            push_warning(&mut warnings, &path_item_loc, "路径定义不是对象，已跳过");
            continue;
        };

        let path_item_params = collect_parameters(
            root,
            path_item_obj.get("parameters"),
            &format!("{path_item_loc}.parameters"),
            &mut warnings,
        );
        let path_item_server = path_item_obj
            .get("servers")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(Value::as_object)
            .and_then(expand_server_url);

        // Warn on unsupported methods (e.g. trace, query) or unknown keys.
        for key in path_item_obj.keys() {
            let lower = key.to_ascii_lowercase();
            let is_supported_method = SUPPORTED_METHODS.iter().any(|(m, _)| *m == lower);
            let is_metadata = matches!(
                key.as_str(),
                "summary" | "description" | "servers" | "parameters" | "$ref"
            ) || key.starts_with("x-");
            if !is_supported_method && !is_metadata {
                push_warning(
                    &mut warnings,
                    format!("{path_item_loc}.{key}"),
                    format!("不支持的 HTTP 方法或路径字段 {key}，已跳过"),
                );
            }
        }

        for (method_key, http_method) in SUPPORTED_METHODS {
            let Some(op_val) = path_item_obj
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(method_key))
                .map(|(_, v)| v)
            else {
                continue;
            };
            let op_loc = format!("{path_item_loc}.{method_key}");
            let Some(op_obj) = op_val.as_object() else {
                push_warning(&mut warnings, &op_loc, "操作定义不是对象，已跳过");
                continue;
            };

            if let Some(callbacks) = op_obj.get("callbacks").and_then(Value::as_object) {
                if !callbacks.is_empty() {
                    push_warning(
                        &mut warnings,
                        format!("{op_loc}.callbacks"),
                        "不支持 OpenAPI callbacks 定义，已忽略",
                    );
                }
            }

            let op_name = op_obj
                .get("summary")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    op_obj
                        .get("operationId")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                })
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("{} {}", http_method.as_str(), raw_path));

            let op_server = op_obj
                .get("servers")
                .and_then(Value::as_array)
                .and_then(|arr| arr.first())
                .and_then(Value::as_object)
                .and_then(expand_server_url)
                .or_else(|| path_item_server.clone());

            let url_prefix = op_server.unwrap_or_else(|| "{{baseUrl}}".to_string());
            let converted_path = convert_path_templates(raw_path);
            let full_url = format!("{url_prefix}{converted_path}");

            let mut request = Request::new(op_name, http_method, full_url);
            request.description = op_obj
                .get("description")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|d| !d.is_empty())
                .map(ToString::to_string);

            request.auth = resolve_security_requirement(
                op_obj.get("security"),
                true,
                &security_schemes,
                &format!("{op_loc}.security"),
                &mut warnings,
            );

            let op_params = collect_parameters(
                root,
                op_obj.get("parameters"),
                &format!("{op_loc}.parameters"),
                &mut warnings,
            );
            let merged_params = merge_parameters(path_item_params.clone(), op_params);

            let mut swagger_body_param: Option<(&Map<String, Value>, String)> = None;
            let mut swagger_form_params: Vec<(&Map<String, Value>, String)> = Vec::new();

            for (param_obj, param_loc) in merged_params {
                let param_name = param_obj
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or("");
                let param_in = param_obj
                    .get("in")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if param_name.is_empty() && param_in != "body" {
                    push_warning(&mut warnings, &param_loc, "参数缺少 name，已跳过");
                    continue;
                }
                let required = param_obj
                    .get("required")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);

                match param_in.as_str() {
                    "query" => {
                        let (value, has_explicit) =
                            extract_param_value(root, param_obj, &param_loc, &mut warnings);
                        request.query.push(Param {
                            key: param_name.to_string(),
                            value,
                            enabled: required || has_explicit,
                            secret: false,
                        });
                    }
                    "header" => {
                        let (value, has_explicit) =
                            extract_param_value(root, param_obj, &param_loc, &mut warnings);
                        request.headers.push(Param {
                            key: param_name.to_string(),
                            value,
                            enabled: required || has_explicit,
                            secret: false,
                        });
                    }
                    "path" => {
                        let (value, has_explicit) =
                            extract_param_value(root, param_obj, &param_loc, &mut warnings);
                        if has_explicit
                            && !value.is_empty()
                            && !collection.variables.iter().any(|var| var.key == param_name)
                        {
                            collection
                                .variables
                                .push(Variable::new(param_name.to_string(), value));
                        }
                    }
                    "cookie" => {
                        push_warning(
                            &mut warnings,
                            &param_loc,
                            format!("不支持自动映射 cookie 参数 {param_name}，已跳过"),
                        );
                    }
                    "body" if version == SpecVersion::Swagger2 => {
                        swagger_body_param = Some((param_obj, param_loc));
                    }
                    "formdata" if version == SpecVersion::Swagger2 => {
                        swagger_form_params.push((param_obj, param_loc));
                    }
                    other => {
                        push_warning(
                            &mut warnings,
                            &param_loc,
                            format!("不支持的参数位置 in={other:?}，已跳过"),
                        );
                    }
                }
            }

            request.body = match version {
                SpecVersion::OpenApi3 => match op_obj.get("requestBody") {
                    Some(raw_body) => build_oas3_request_body(
                        root,
                        raw_body,
                        &format!("{op_loc}.requestBody"),
                        &mut warnings,
                    ),
                    None => RequestBody::None,
                },
                SpecVersion::Swagger2 => {
                    let effective_consumes =
                        extract_consumes(op_obj).unwrap_or_else(|| root_consumes.clone());
                    build_swagger2_body(
                        root,
                        swagger_body_param,
                        &swagger_form_params,
                        &effective_consumes,
                        &mut warnings,
                    )
                }
            };

            let folder_path = match options.grouping {
                OpenApiGrouping::Tags => {
                    let first_tag = op_obj
                        .get("tags")
                        .and_then(Value::as_array)
                        .and_then(|tags| {
                            tags.iter()
                                .filter_map(Value::as_str)
                                .map(str::trim)
                                .find(|tag| !tag.is_empty())
                        });
                    match first_tag {
                        Some(tag) => vec![tag.to_string()],
                        None => Vec::new(),
                    }
                }
                OpenApiGrouping::Path => static_path_folder_segments(raw_path),
            };

            insert_into_folder_path(
                &mut collection.items,
                &folder_path,
                &tag_descriptions,
                request,
            );
        }
    }

    validate_collection(&collection)?;
    Ok(ImportedCollection {
        collection,
        warnings,
    })
}
