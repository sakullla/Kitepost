//! Purely offline format detection for imported API documents.
//!
//! Supports JSON and YAML documents and recognises:
//! - Postman Collection v2.1 (`postman_collection`)
//! - Postman Environment (`postman_environment`)
//! - OpenAPI 3.0/3.1 & Swagger 2.0 (`openapi`)
//! - Insomnia v4 (`insomnia`)
//! - HAR 1.2 (`har`)
//!
//! Nothing is ever fetched over the network or executed during detection.

use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Number, Value};
use yaml_rust2::{Yaml, YamlLoader};

use crate::error::{KitepostError, Result};

pub(crate) const MAX_YAML_DEPTH: usize = 64;

/// Supported import formats recognised by [`detect_import_format`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DetectedImportFormat {
    PostmanCollection,
    PostmanEnvironment,
    OpenApi,
    Insomnia,
    Har,
    Unknown,
}

impl DetectedImportFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PostmanCollection => "postman_collection",
            Self::PostmanEnvironment => "postman_environment",
            Self::OpenApi => "openapi",
            Self::Insomnia => "insomnia",
            Self::Har => "har",
            Self::Unknown => "unknown",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::PostmanCollection => "Postman Collection v2.1",
            Self::PostmanEnvironment => "Postman Environment",
            Self::OpenApi => "OpenAPI / Swagger",
            Self::Insomnia => "Insomnia v4",
            Self::Har => "HAR 1.2",
            Self::Unknown => "未知格式",
        }
    }
}

/// Preview metadata returned by [`inspect_import_text`] / [`inspect_import_file`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectedImportInfo {
    pub format: DetectedImportFormat,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item_count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Parse a JSON or YAML text payload into a `serde_json::Value`, enforcing
/// `MAX_YAML_DEPTH` against deeply nested YAML payloads.
///
/// Returns `(value, had_multiple_yaml_docs)`.
pub(crate) fn parse_json_or_yaml(text: &str, doc_label: &str) -> Result<(Value, bool)> {
    let trimmed = text.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return Err(KitepostError::corrupt_data(format!("{doc_label} 文档为空")).with_path("$"));
    }

    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        match serde_json::from_str::<Value>(trimmed) {
            Ok(value) => return Ok((value, false)),
            Err(json_err) => match YamlLoader::load_from_str(trimmed) {
                Ok(docs) if !docs.is_empty() => {
                    let multi = docs.len() > 1;
                    let value = yaml_to_json(&docs[0], 0)?;
                    return Ok((value, multi));
                }
                _ => {
                    return Err(KitepostError::corrupt_data(format!(
                        "解析 {doc_label} JSON 失败: {json_err}"
                    ))
                    .with_path("$"));
                }
            },
        }
    }

    let docs = YamlLoader::load_from_str(trimmed).map_err(|err| {
        KitepostError::corrupt_data(format!("解析 {doc_label} YAML 失败: {err}")).with_path("$")
    })?;
    if docs.is_empty() {
        return Err(
            KitepostError::corrupt_data(format!("{doc_label} YAML 文档为空")).with_path("$"),
        );
    }
    let multi = docs.len() > 1;
    let value = yaml_to_json(&docs[0], 0)?;
    Ok((value, multi))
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
        return Err(KitepostError::corrupt_data("YAML 嵌套层级过深，已拒绝解析").with_path("$"));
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
        Yaml::Alias(_) | Yaml::BadValue => {
            Err(KitepostError::corrupt_data("YAML 包含无效或未解析的节点").with_path("$"))
        }
    }
}

/// Purely offline format detection from file name and text content.
pub fn detect_import_format(file_name: &str, text: &str) -> DetectedImportFormat {
    inspect_import_text(file_name, text).format
}

/// Inspect raw text and optional file name to detect format and preview metadata.
pub fn inspect_import_text(file_name: &str, text: &str) -> DetectedImportInfo {
    let trimmed = text.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return unknown_info("导入内容为空");
    }

    let Ok((value, _)) = parse_json_or_yaml(trimmed, "导入") else {
        return unknown_info("无法解析为有效的 JSON 或 YAML 文档");
    };

    let Some(root) = value.as_object() else {
        return unknown_info("文档顶层不是对象结构");
    };

    // 1. Insomnia v4 export (JSON or YAML)
    if root.get("_type").and_then(Value::as_str) == Some("export")
        && root.get("resources").and_then(Value::as_array).is_some()
    {
        let resources = root
            .get("resources")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let workspace_name = resources
            .iter()
            .filter_map(Value::as_object)
            .find(|res| res.get("_type").and_then(Value::as_str) == Some("workspace"))
            .and_then(|res| res.get("name").and_then(Value::as_str))
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .or_else(|| file_stem_name(file_name));
        let request_count = resources
            .iter()
            .filter_map(Value::as_object)
            .filter(|res| res.get("_type").and_then(Value::as_str) == Some("request"))
            .count();
        let format_version = root.get("__export_format").and_then(Value::as_i64);
        let detail = match format_version {
            Some(v) if v != 4 => Some(format!("检测到 Insomnia v{v}（当前仅支持 v4）")),
            _ => None,
        };
        return DetectedImportInfo {
            format: DetectedImportFormat::Insomnia,
            label: DetectedImportFormat::Insomnia.label().to_string(),
            name: workspace_name,
            item_count: Some(request_count),
            detail,
        };
    }

    // 2. HAR 1.2
    if let Some(log) = root.get("log").and_then(Value::as_object) {
        if let Some(entries) = log.get("entries").and_then(Value::as_array) {
            let name = log
                .get("pages")
                .and_then(Value::as_array)
                .and_then(|pages| pages.first())
                .and_then(Value::as_object)
                .and_then(|page| page.get("title").and_then(Value::as_str))
                .map(str::trim)
                .filter(|title| !title.is_empty())
                .map(str::to_string)
                .or_else(|| file_stem_name(file_name));
            let version = log.get("version").and_then(Value::as_str).unwrap_or("1.2");
            return DetectedImportInfo {
                format: DetectedImportFormat::Har,
                label: format!("HAR {version}"),
                name,
                item_count: Some(entries.len()),
                detail: None,
            };
        }
    }

    // 3. OpenAPI 3.x / Swagger 2.0
    if let Some(openapi_ver) = root.get("openapi").and_then(Value::as_str) {
        let name = root
            .get("info")
            .and_then(Value::as_object)
            .and_then(|info| info.get("title").and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| file_stem_name(file_name));
        let op_count = count_openapi_operations(root.get("paths"));
        return DetectedImportInfo {
            format: DetectedImportFormat::OpenApi,
            label: format!("OpenAPI {openapi_ver}"),
            name,
            item_count: Some(op_count),
            detail: None,
        };
    }
    if let Some(swagger_ver) = root.get("swagger").and_then(Value::as_str) {
        let name = root
            .get("info")
            .and_then(Value::as_object)
            .and_then(|info| info.get("title").and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| file_stem_name(file_name));
        let op_count = count_openapi_operations(root.get("paths"));
        return DetectedImportInfo {
            format: DetectedImportFormat::OpenApi,
            label: format!("Swagger {swagger_ver}"),
            name,
            item_count: Some(op_count),
            detail: None,
        };
    }

    // 4. Postman Collection v2.1
    let has_postman_info = root.get("info").and_then(Value::as_object).is_some();
    let has_postman_items = root.get("item").and_then(Value::as_array).is_some();
    let has_values = root.get("values").and_then(Value::as_array).is_some();
    if has_postman_info && has_postman_items && !has_values {
        let info = root.get("info").and_then(Value::as_object);
        let name = info
            .and_then(|obj| obj.get("name").and_then(Value::as_str))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| file_stem_name(file_name));
        let count = root
            .get("item")
            .and_then(Value::as_array)
            .map(|items| count_postman_requests(items))
            .unwrap_or(0);
        return DetectedImportInfo {
            format: DetectedImportFormat::PostmanCollection,
            label: DetectedImportFormat::PostmanCollection.label().to_string(),
            name,
            item_count: Some(count),
            detail: None,
        };
    }

    // 5. Postman Environment
    if has_values && !has_postman_info && !has_postman_items {
        let scope_ok = match root.get("_postman_variable_scope").and_then(Value::as_str) {
            Some(scope) => scope.eq_ignore_ascii_case("environment"),
            None => root.get("name").and_then(Value::as_str).is_some(),
        };
        if scope_ok {
            let name = root
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| file_stem_name(file_name));
            let count = root
                .get("values")
                .and_then(Value::as_array)
                .map(Vec::len)
                .unwrap_or(0);
            return DetectedImportInfo {
                format: DetectedImportFormat::PostmanEnvironment,
                label: DetectedImportFormat::PostmanEnvironment.label().to_string(),
                name,
                item_count: Some(count),
                detail: None,
            };
        }
    }

    unknown_info("未能匹配 Postman / OpenAPI / Insomnia / HAR 格式特征")
}

/// Read a local file and detect its import format without modifying any
/// workspace state.
pub fn inspect_import_file(path: impl AsRef<Path>) -> Result<DetectedImportInfo> {
    let path = path.as_ref();
    let text = fs::read_to_string(path).map_err(|err| {
        let mut error = KitepostError::from(err);
        if error.path.is_none() {
            error.path = Some(path.display().to_string());
        }
        error
    })?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    Ok(inspect_import_text(file_name, &text))
}

fn unknown_info(detail: impl Into<String>) -> DetectedImportInfo {
    DetectedImportInfo {
        format: DetectedImportFormat::Unknown,
        label: DetectedImportFormat::Unknown.label().to_string(),
        name: None,
        item_count: None,
        detail: Some(detail.into()),
    }
}

fn file_stem_name(file_name: &str) -> Option<String> {
    let trimmed = file_name.trim();
    if trimmed.is_empty() {
        return None;
    }
    Path::new(trimmed)
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn count_openapi_operations(paths: Option<&Value>) -> usize {
    const METHODS: &[&str] = &["get", "post", "put", "patch", "delete", "head", "options"];
    let Some(map) = paths.and_then(Value::as_object) else {
        return 0;
    };
    let mut count = 0usize;
    for path_item in map.values() {
        if let Some(obj) = path_item.as_object() {
            for key in obj.keys() {
                if METHODS.iter().any(|m| key.eq_ignore_ascii_case(m)) {
                    count += 1;
                }
            }
        }
    }
    count
}

fn count_postman_requests(items: &[Value]) -> usize {
    let mut count = 0usize;
    for item in items {
        if let Some(obj) = item.as_object() {
            if let Some(children) = obj.get("item").and_then(Value::as_array) {
                count += count_postman_requests(children);
            } else if obj.contains_key("request") {
                count += 1;
            }
        }
    }
    count
}
