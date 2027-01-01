//! Postman Collection v2.1 and environment JSON import/export.
//!
//! Import is a pure transformation over pasted/read JSON: scripts are never
//! executed and no requests are sent. Every construct that cannot be mapped
//! into the Kitepost model is reported as an [`ImportWarning`] carrying the
//! JSON path inside the source document and the reason, instead of being
//! silently dropped.
//!
//! Export produces Postman-compatible JSON. By default secret variable values
//! and literal credentials are removed/redacted while variable keys, `{{...}}`
//! references and the `type = "secret"` marker are preserved; callers that
//! explicitly want raw values can pass [`ExportOptions { include_secrets: true }`].

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use crate::error::{KitepostError, Result};
use crate::model::{
    ApiKeyLocation, Auth, Collection, Environment, Folder, FormPart, HttpMethod, Item, Param,
    Request, RequestBody, ScriptEvent, ScriptStage, Scripts, Variable,
};
use crate::redact::{
    is_variable_reference, redact_request_snapshot, Redactor, REDACTED_PLACEHOLDER,
};
use crate::store::{validate_collection, validate_environment, Workspace};

/// Schema URL written to exported Collection v2.1 documents.
pub const POSTMAN_COLLECTION_SCHEMA: &str =
    "https://schema.getpostman.com/json/collection/v2.1.0/collection.json";

/// One unmappable/unsupported field found while importing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportWarning {
    /// Path inside the imported JSON document, e.g. `item[1].request.body.mode`.
    pub path: String,
    /// Human readable reason why the field could not be converted.
    pub reason: String,
}

impl ImportWarning {
    pub fn new(path: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            reason: reason.into(),
        }
    }
}

impl fmt::Display for ImportWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path, self.reason)
    }
}

/// Result of importing a Postman Collection v2.1 document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedCollection {
    pub collection: Collection,
    pub warnings: Vec<ImportWarning>,
}

/// Result of importing a Postman environment document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedEnvironment {
    pub environment: Environment,
    pub warnings: Vec<ImportWarning>,
}

/// Either kind of Postman document recognised by [`import_postman_json`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PostmanImport {
    Collection(ImportedCollection),
    Environment(ImportedEnvironment),
}

/// Export options. Defaults intentionally exclude secret plaintext.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ExportOptions {
    /// When true, secret values and literal credentials are exported verbatim.
    /// Defaults to `false`.
    pub include_secrets: bool,
}

fn corrupt(path: impl std::fmt::Display, message: impl Into<String>) -> KitepostError {
    let path = path.to_string();
    let message = message.into();
    KitepostError::corrupt_data(format!("{path}: {message}")).with_path(path)
}

fn push_warning(
    warnings: &mut Vec<ImportWarning>,
    path: impl Into<String>,
    reason: impl Into<String>,
) {
    warnings.push(ImportWarning::new(path, reason));
}

fn stringish(value: &Value, path: &str, warnings: &mut Vec<ImportWarning>, label: &str) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => {
            push_warning(
                warnings,
                path,
                format!("{label}不是字符串，已转换为字符串"),
            );
            other.to_string()
        }
    }
}

fn parse_description(
    value: Option<&Value>,
    path: &str,
    warnings: &mut Vec<ImportWarning>,
) -> Option<String> {
    match value {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => {
            if text.is_empty() {
                None
            } else {
                Some(text.clone())
            }
        }
        Some(Value::Object(obj)) => match obj.get("content") {
            Some(Value::String(text)) if !text.is_empty() => Some(text.clone()),
            Some(Value::String(_)) => None,
            Some(other) => {
                push_warning(
                    warnings,
                    format!("{path}.content"),
                    "描述内容不是字符串，已忽略",
                );
                let _ = other;
                None
            }
            None => {
                push_warning(warnings, path, "描述对象缺少 content，已忽略");
                None
            }
        },
        Some(_) => {
            push_warning(warnings, path, "无法识别的描述格式，已忽略");
            None
        }
    }
}

fn parse_variables(
    value: Option<&Value>,
    path: &str,
    warnings: &mut Vec<ImportWarning>,
) -> Result<Vec<Variable>> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let Some(entries) = value.as_array() else {
        return Err(corrupt(path, "变量列表必须为数组"));
    };
    let mut out = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let item_path = format!("{path}[{index}]");
        let Some(obj) = entry.as_object() else {
            push_warning(warnings, item_path.clone(), "变量条目不是对象，已跳过");
            continue;
        };
        let key = match obj.get("key") {
            Some(Value::String(key)) if !key.trim().is_empty() => key.clone(),
            Some(Value::String(_)) | None | Some(Value::Null) => {
                push_warning(
                    warnings,
                    format!("{item_path}.key"),
                    "变量缺少 key，已跳过该变量",
                );
                continue;
            }
            Some(other) => {
                let key = stringish(other, &format!("{item_path}.key"), warnings, "变量键");
                if key.trim().is_empty() {
                    push_warning(
                        warnings,
                        format!("{item_path}.key"),
                        "变量 key 为空，已跳过该变量",
                    );
                    continue;
                }
                key
            }
        };
        let value = match obj.get("value") {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(text)) => text.clone(),
            Some(other) => stringish(other, &format!("{item_path}.value"), warnings, "变量值"),
        };
        let enabled = if let Some(raw) = obj.get("enabled") {
            match raw.as_bool() {
                Some(flag) => flag,
                None => {
                    push_warning(
                        warnings,
                        format!("{item_path}.enabled"),
                        "enabled 不是布尔值，按启用处理",
                    );
                    true
                }
            }
        } else if let Some(raw) = obj.get("disabled") {
            !raw.as_bool().unwrap_or_else(|| {
                push_warning(
                    warnings,
                    format!("{item_path}.disabled"),
                    "disabled 不是布尔值，按启用处理",
                );
                false
            })
        } else {
            true
        };
        let type_name = obj
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim();
        let secret = type_name.eq_ignore_ascii_case("secret")
            || obj.get("secret").and_then(Value::as_bool).unwrap_or(false);
        if !type_name.is_empty()
            && !secret
            && !matches!(
                type_name.to_ascii_lowercase().as_str(),
                "default" | "text" | "string" | "plain" | "any"
            )
        {
            push_warning(
                warnings,
                format!("{item_path}.type"),
                format!("不支持的变量类型 {type_name}，按普通变量处理"),
            );
        }
        for field in obj.keys() {
            if !matches!(
                field.as_str(),
                "key" | "value" | "type" | "enabled" | "disabled" | "secret" | "id"
            ) {
                push_warning(
                    warnings,
                    format!("{item_path}.{field}"),
                    format!("不支持的变量字段 {field}，已忽略"),
                );
            }
        }
        out.push(Variable {
            key,
            value,
            enabled,
            secret,
        });
    }
    Ok(out)
}

fn parse_events(
    value: Option<&Value>,
    path: &str,
    warnings: &mut Vec<ImportWarning>,
) -> Result<Scripts> {
    let mut scripts = Scripts::new();
    let Some(value) = value else {
        return Ok(scripts);
    };
    if value.is_null() {
        return Ok(scripts);
    }
    let Some(events) = value.as_array() else {
        return Err(corrupt(path, "event 必须为数组"));
    };
    for (index, event) in events.iter().enumerate() {
        let event_path = format!("{path}[{index}]");
        let Some(obj) = event.as_object() else {
            push_warning(warnings, event_path.clone(), "脚本事件不是对象，已跳过");
            continue;
        };
        if obj.get("disabled").and_then(Value::as_bool) == Some(true) {
            push_warning(
                warnings,
                format!("{event_path}.disabled"),
                "已禁用的脚本事件未导入",
            );
            continue;
        }
        let Some(listen) = obj.get("listen").and_then(Value::as_str) else {
            push_warning(
                warnings,
                format!("{event_path}.listen"),
                "脚本事件缺少 listen，已跳过",
            );
            continue;
        };
        let stage = match listen.trim().to_ascii_lowercase().as_str() {
            "prerequest" | "pre-request" | "pre_request" => ScriptStage::PreRequest,
            "test" | "post-response" | "postresponse" | "post_response" => {
                ScriptStage::PostResponse
            }
            other => {
                push_warning(
                    warnings,
                    format!("{event_path}.listen"),
                    format!("不支持的脚本事件类型 {other}，已跳过"),
                );
                continue;
            }
        };
        let Some(script) = obj.get("script").and_then(Value::as_object) else {
            push_warning(
                warnings,
                format!("{event_path}.script"),
                "脚本事件缺少 script 对象，已跳过",
            );
            continue;
        };
        if let Some(Value::String(script_type)) = script.get("type") {
            if !script_type.is_empty()
                && !script_type.eq_ignore_ascii_case("text/javascript")
                && !script_type.eq_ignore_ascii_case("application/javascript")
            {
                push_warning(
                    warnings,
                    format!("{event_path}.script.type"),
                    format!("不支持的脚本类型 {script_type}，按纯文本脚本导入"),
                );
            }
        }
        let mut code = String::new();
        match script.get("exec") {
            None | Some(Value::Null) => {}
            Some(Value::String(text)) => code = text.clone(),
            Some(Value::Array(lines)) => {
                let mut parts = Vec::with_capacity(lines.len());
                for (line_index, line) in lines.iter().enumerate() {
                    match line {
                        Value::String(text) => parts.push(text.clone()),
                        other => parts.push(stringish(
                            other,
                            &format!("{event_path}.script.exec[{line_index}]"),
                            warnings,
                            "脚本行",
                        )),
                    }
                }
                code = parts.join("\n");
            }
            Some(_) => {
                push_warning(
                    warnings,
                    format!("{event_path}.script.exec"),
                    "脚本 exec 既不是字符串也不是数组，已跳过",
                );
                continue;
            }
        }
        if let Some(src) = script.get("src") {
            let has_src = match src {
                Value::Null => false,
                Value::String(text) => !text.is_empty(),
                Value::Array(items) => !items.is_empty(),
                _ => true,
            };
            if has_src {
                push_warning(
                    warnings,
                    format!("{event_path}.script.src"),
                    "不支持外部脚本 src，未导入其内容",
                );
            }
        }
        for field in script.keys() {
            if !matches!(field.as_str(), "type" | "exec" | "src" | "id" | "name") {
                push_warning(
                    warnings,
                    format!("{event_path}.script.{field}"),
                    format!("不支持的脚本字段 {field}，已忽略"),
                );
            }
        }
        if code.is_empty() {
            continue;
        }
        scripts.events.push(ScriptEvent { stage, code });
    }
    Ok(scripts)
}

fn auth_section_values(
    auth_obj: &Map<String, Value>,
    kind: &str,
    path: &str,
    warnings: &mut Vec<ImportWarning>,
) -> Map<String, Value> {
    let mut fields = Map::new();
    let section_path = format!("{path}.{kind}");
    let Some(section) = auth_obj.get(kind) else {
        return fields;
    };
    match section {
        Value::Null => {}
        Value::Array(entries) => {
            for (index, entry) in entries.iter().enumerate() {
                let entry_path = format!("{section_path}[{index}]");
                let Some(obj) = entry.as_object() else {
                    push_warning(warnings, entry_path, "鉴权条目不是对象，已忽略");
                    continue;
                };
                let Some(Value::String(key)) = obj.get("key") else {
                    push_warning(
                        warnings,
                        format!("{entry_path}.key"),
                        "鉴权条目缺少 key，已忽略",
                    );
                    continue;
                };
                let value = match obj.get("value") {
                    None | Some(Value::Null) => String::new(),
                    Some(Value::String(text)) => text.clone(),
                    Some(other) => {
                        stringish(other, &format!("{entry_path}.value"), warnings, "鉴权值")
                    }
                };
                fields.insert(key.clone(), Value::String(value));
            }
        }
        Value::Object(map) => {
            for (key, value) in map {
                let converted = match value {
                    Value::String(text) => text.clone(),
                    Value::Null => String::new(),
                    other => stringish(other, &format!("{section_path}.{key}"), warnings, "鉴权值"),
                };
                fields.insert(key.clone(), Value::String(converted));
            }
        }
        Value::String(text) => {
            fields.insert(kind.to_string(), Value::String(text.clone()));
        }
        _ => {
            push_warning(warnings, section_path, "鉴权配置格式无法识别，已忽略");
        }
    }
    fields
}

fn take_auth_field(
    fields: &mut Map<String, Value>,
    allowed: &[&str],
    kind: &str,
    path: &str,
    warnings: &mut Vec<ImportWarning>,
) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let keys: Vec<String> = fields.keys().cloned().collect();
    for key in keys {
        let value = fields.remove(&key).unwrap_or(Value::Null);
        if !allowed.contains(&key.as_str()) {
            push_warning(
                warnings,
                format!("{path}.{kind}.{key}"),
                format!("不支持的鉴权字段 {key}，已忽略"),
            );
            continue;
        }
        let text = match value {
            Value::String(text) => text,
            Value::Null => String::new(),
            other => other.to_string(),
        };
        out.insert(key, text);
    }
    out
}

fn parse_auth(
    value: Option<&Value>,
    path: &str,
    warnings: &mut Vec<ImportWarning>,
) -> Auth {
    let Some(value) = value else {
        return Auth::Inherit;
    };
    if value.is_null() {
        return Auth::Inherit;
    }
    let Some(obj) = value.as_object() else {
        push_warning(warnings, path, "auth 不是对象，按继承处理");
        return Auth::Inherit;
    };
    if obj.is_empty() {
        return Auth::Inherit;
    }
    let Some(auth_type) = obj.get("type").and_then(Value::as_str) else {
        push_warning(warnings, format!("{path}.type"), "auth 缺少 type，按继承处理");
        return Auth::Inherit;
    };
    match auth_type.trim().to_ascii_lowercase().as_str() {
        "noauth" | "none" => Auth::None,
        "inherit" => Auth::Inherit,
        "basic" => {
            let mut fields = auth_section_values(obj, "basic", path, warnings);
            let values = take_auth_field(
                &mut fields,
                &["username", "password"],
                "basic",
                path,
                warnings,
            );
            Auth::Basic {
                username: values.get("username").cloned().unwrap_or_default(),
                password: values.get("password").cloned().unwrap_or_default(),
            }
        }
        "bearer" => {
            let mut fields = auth_section_values(obj, "bearer", path, warnings);
            let mut values =
                take_auth_field(&mut fields, &["token"], "bearer", path, warnings);
            Auth::Bearer {
                token: values.remove("token").unwrap_or_default(),
            }
        }
        "apikey" => {
            let mut fields = auth_section_values(obj, "apikey", path, warnings);
            let mut values = take_auth_field(
                &mut fields,
                &["key", "value", "in"],
                "apikey",
                path,
                warnings,
            );
            let location = match values
                .remove("in")
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase()
                .as_str()
            {
                "" | "header" => ApiKeyLocation::Header,
                "query" => ApiKeyLocation::Query,
                other => {
                    push_warning(
                        warnings,
                        format!("{path}.apikey.in"),
                        format!("不支持的 API Key 位置 {other}，按 header 处理"),
                    );
                    ApiKeyLocation::Header
                }
            };
            Auth::ApiKey {
                location,
                key: values.remove("key").unwrap_or_default(),
                value: values.remove("value").unwrap_or_default(),
            }
        }
        other => {
            push_warning(
                warnings,
                format!("{path}.type"),
                format!("不支持的鉴权类型 {other}，按继承处理"),
            );
            Auth::Inherit
        }
    }
}

fn percent_decode(input: &str) -> String {
    percent_encoding::percent_decode_str(input)
        .decode_utf8_lossy()
        .into_owned()
}

fn split_url_query(raw: &str) -> (String, Vec<Param>) {
    let Some((base, query)) = raw.split_once('?') else {
        return (raw.to_string(), Vec::new());
    };
    let mut params = Vec::new();
    for segment in query.split('&') {
        if segment.is_empty() {
            continue;
        }
        let (key, value) = match segment.split_once('=') {
            Some((key, value)) => (percent_decode(key), percent_decode(value)),
            None => (percent_decode(segment), String::new()),
        };
        params.push(Param {
            key,
            value,
            enabled: true,
            secret: false,
        });
    }
    (base.to_string(), params)
}

fn parse_param_list(
    value: Option<&Value>,
    path: &str,
    warnings: &mut Vec<ImportWarning>,
    label: &str,
) -> Result<Vec<Param>> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    if value.is_null() {
        return Ok(Vec::new());
    }
    let Some(entries) = value.as_array() else {
        return Err(corrupt(path, format!("{label}必须为数组")));
    };
    let mut out = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let item_path = format!("{path}[{index}]");
        let Some(obj) = entry.as_object() else {
            push_warning(warnings, item_path.clone(), "列表条目不是对象，已跳过");
            continue;
        };
        let key = match obj.get("key") {
            Some(Value::String(key)) => key.clone(),
            None | Some(Value::Null) => String::new(),
            Some(other) => stringish(other, &format!("{item_path}.key"), warnings, "键"),
        };
        let value = match obj.get("value") {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(text)) => text.clone(),
            Some(other) => stringish(other, &format!("{item_path}.value"), warnings, "值"),
        };
        let enabled = if let Some(raw) = obj.get("enabled") {
            match raw.as_bool() {
                Some(flag) => flag,
                None => {
                    push_warning(
                        warnings,
                        format!("{item_path}.enabled"),
                        "enabled 不是布尔值，按启用处理",
                    );
                    true
                }
            }
        } else if let Some(raw) = obj.get("disabled") {
            !raw.as_bool().unwrap_or_else(|| {
                push_warning(
                    warnings,
                    format!("{item_path}.disabled"),
                    "disabled 不是布尔值，按启用处理",
                );
                false
            })
        } else {
            true
        };
        if key.is_empty() && value.is_empty() {
            // Postman editors commonly persist an empty placeholder row.
            continue;
        }
        let secret = obj.get("secret").and_then(Value::as_bool).unwrap_or(false)
            || obj
                .get("type")
                .and_then(Value::as_str)
                .map(|t| t.eq_ignore_ascii_case("secret"))
                .unwrap_or(false);
        out.push(Param {
            key,
            value,
            enabled,
            secret,
        });
    }
    Ok(out)
}

fn build_url_from_parts(
    obj: &Map<String, Value>,
    path: &str,
    warnings: &mut Vec<ImportWarning>,
) -> Result<String> {
    let protocol = obj.get("protocol").and_then(Value::as_str).unwrap_or("");
    let host = match obj.get("host") {
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("."),
        Some(Value::String(host)) => host.clone(),
        _ => String::new(),
    };
    let port = match obj.get("port") {
        Some(Value::String(port)) => port.clone(),
        Some(Value::Number(number)) => number.to_string(),
        _ => String::new(),
    };
    let path_part = match obj.get("path") {
        Some(Value::Array(parts)) => {
            let joined = parts
                .iter()
                .map(|part| match part {
                    Value::String(text) => text.clone(),
                    other => other.to_string(),
                })
                .collect::<Vec<_>>()
                .join("/");
            if joined.is_empty() {
                String::new()
            } else if joined.starts_with('/') {
                joined
            } else {
                format!("/{joined}")
            }
        }
        Some(Value::String(text)) => {
            if text.is_empty() {
                String::new()
            } else if text.starts_with('/') {
                text.clone()
            } else {
                format!("/{text}")
            }
        }
        _ => String::new(),
    };
    if host.is_empty() && path_part.is_empty() {
        push_warning(
            warnings,
            path,
            "URL 对象既没有 raw 也没有可重建的 host/path",
        );
        return Err(corrupt(path, "请求缺少有效的 url"));
    }
    let mut url = String::new();
    if !protocol.is_empty() && !host.is_empty() {
        url.push_str(protocol);
        url.push_str("://");
    }
    url.push_str(&host);
    if !port.is_empty() {
        url.push(':');
        url.push_str(&port);
    }
    url.push_str(&path_part);
    Ok(url)
}

fn parse_url(
    value: Option<&Value>,
    path: &str,
    warnings: &mut Vec<ImportWarning>,
) -> Result<(String, Vec<Param>)> {
    let Some(value) = value else {
        return Err(corrupt(path, "请求缺少 url"));
    };
    match value {
        Value::String(raw) => {
            if raw.trim().is_empty() {
                return Err(corrupt(path, "url 不能为空"));
            }
            Ok(split_url_query(raw))
        }
        Value::Object(obj) => {
            if let Some(vars) = obj.get("variable") {
                let has_vars = match vars {
                    Value::Array(items) => !items.is_empty(),
                    Value::Null => false,
                    _ => true,
                };
                if has_vars {
                    push_warning(
                        warnings,
                        format!("{path}.variable"),
                        "不支持 Postman 路径变量定义，请手动改写为 {{变量}} 引用",
                    );
                }
            }
            if let Some(hash) = obj.get("hash") {
                let has_hash = match hash {
                    Value::Null => false,
                    Value::String(text) => !text.is_empty(),
                    _ => true,
                };
                if has_hash {
                    push_warning(
                        warnings,
                        format!("{path}.hash"),
                        "不支持 URL hash 片段，已忽略",
                    );
                }
            }
            let raw = obj.get("raw").and_then(Value::as_str);
            let base = if let Some(raw) = raw {
                split_url_query(raw).0
            } else {
                build_url_from_parts(obj, path, warnings)?
            };
            let query = if obj.get("query").map_or(false, Value::is_array) {
                parse_param_list(
                    obj.get("query"),
                    &format!("{path}.query"),
                    warnings,
                    "URL 查询参数",
                )?
            } else if let Some(raw) = raw {
                split_url_query(raw).1
            } else {
                Vec::new()
            };
            if base.trim().is_empty() {
                return Err(corrupt(format!("{path}.raw"), "url 不能为空"));
            }
            Ok((base, query))
        }
        _ => Err(corrupt(path, "url 必须为字符串或对象")),
    }
}

fn language_to_content_type(language: &str) -> Option<&'static str> {
    match language.trim().to_ascii_lowercase().as_str() {
        "json" => Some("application/json"),
        "xml" => Some("application/xml"),
        "html" => Some("text/html"),
        "javascript" => Some("application/javascript"),
        "text" | "plain" => Some("text/plain"),
        _ => None,
    }
}

fn content_type_to_language(content_type: &str) -> Option<&'static str> {
    let media_type = content_type
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    match media_type.as_str() {
        "application/json" => Some("json"),
        "application/xml" | "text/xml" => Some("xml"),
        "text/html" => Some("html"),
        "application/javascript" | "text/javascript" => Some("javascript"),
        "text/plain" => Some("text"),
        _ => None,
    }
}

fn parse_body(
    value: Option<&Value>,
    path: &str,
    warnings: &mut Vec<ImportWarning>,
) -> Result<RequestBody> {
    let Some(value) = value else {
        return Ok(RequestBody::None);
    };
    if value.is_null() {
        return Ok(RequestBody::None);
    }
    let Some(obj) = value.as_object() else {
        return Err(corrupt(path, "body 必须为对象"));
    };
    if obj.get("disabled").and_then(Value::as_bool) == Some(true) {
        push_warning(
            warnings,
            format!("{path}.disabled"),
            "已禁用的请求体未导入",
        );
        return Ok(RequestBody::None);
    }
    let mode = obj.get("mode").and_then(Value::as_str).unwrap_or("");
    match mode {
        "" | "none" => Ok(RequestBody::None),
        "raw" => {
            let text = match obj.get("raw") {
                None | Some(Value::Null) => String::new(),
                Some(Value::String(text)) => text.clone(),
                Some(other) => stringish(other, &format!("{path}.raw"), warnings, "raw 正文"),
            };
            let mut content_type = obj
                .get("_kitepost_content_type")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if let Some(options) = obj.get("options") {
                match options.as_object() {
                    Some(options_obj) => {
                        for (key, option_value) in options_obj {
                            if key == "raw" {
                                match option_value.as_object() {
                                    Some(raw_options) => {
                                        for (raw_key, raw_value) in raw_options {
                                            if raw_key == "language" {
                                                match raw_value.as_str() {
                                                    Some(language) => {
                                                        if content_type.is_empty() {
                                                            match language_to_content_type(language)
                                                            {
                                                                Some(mapped) => {
                                                                    content_type =
                                                                        mapped.to_string()
                                                                }
                                                                None => push_warning(
                                                                    warnings,
                                                                    format!(
                                                                        "{path}.options.raw.language"
                                                                    ),
                                                                    format!(
                                                                        "无法识别的请求体语言 {language}，未设置 Content-Type"
                                                                    ),
                                                                ),
                                                            }
                                                        }
                                                    }
                                                    None if raw_value.is_null() => {}
                                                    None => push_warning(
                                                        warnings,
                                                        format!("{path}.options.raw.language"),
                                                        "请求体语言不是字符串，已忽略",
                                                    ),
                                                }
                                            } else {
                                                push_warning(
                                                    warnings,
                                                    format!("{path}.options.raw.{raw_key}"),
                                                    format!("无法转换的请求体选项 {raw_key}"),
                                                );
                                            }
                                        }
                                    }
                                    None if option_value.is_null() => {}
                                    None => push_warning(
                                        warnings,
                                        format!("{path}.options.raw"),
                                        "无法转换的请求体选项 raw",
                                    ),
                                }
                            } else if !option_value.is_null() {
                                push_warning(
                                    warnings,
                                    format!("{path}.options.{key}"),
                                    format!("不支持的请求体选项 {key}"),
                                );
                            }
                        }
                    }
                    None if options.is_null() => {}
                    None => push_warning(
                        warnings,
                        format!("{path}.options"),
                        "无法转换的请求体选项",
                    ),
                }
            }
            Ok(RequestBody::Raw { content_type, text })
        }
        "urlencoded" => {
            let params = parse_param_list(
                obj.get("urlencoded"),
                &format!("{path}.urlencoded"),
                warnings,
                "urlencoded 表单",
            )?;
            Ok(RequestBody::UrlEncoded { params })
        }
        "formdata" => {
            let entries = match obj.get("formdata") {
                None | Some(Value::Null) => return Ok(RequestBody::Multipart { parts: Vec::new() }),
                Some(Value::Array(entries)) => entries,
                Some(_) => return Err(corrupt(format!("{path}.formdata"), "formdata 必须为数组")),
            };
            let mut parts = Vec::new();
            for (index, entry) in entries.iter().enumerate() {
                let part_path = format!("{path}.formdata[{index}]");
                let Some(part) = entry.as_object() else {
                    push_warning(warnings, part_path, "formdata 条目不是对象，已跳过");
                    continue;
                };
                let key = match part.get("key") {
                    Some(Value::String(key)) => key.clone(),
                    None | Some(Value::Null) => String::new(),
                    Some(other) => {
                        stringish(other, &format!("{part_path}.key"), warnings, "字段名")
                    }
                };
                let enabled = !part
                    .get("disabled")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                    && part.get("enabled").and_then(Value::as_bool).unwrap_or(true);
                let part_type = part.get("type").and_then(Value::as_str).unwrap_or("text");
                match part_type {
                    "text" => {
                        let value = match part.get("value") {
                            None | Some(Value::Null) => String::new(),
                            Some(Value::String(text)) => text.clone(),
                            Some(other) => stringish(
                                other,
                                &format!("{part_path}.value"),
                                warnings,
                                "字段值",
                            ),
                        };
                        if let Some(content_type) = part.get("contentType") {
                            if !content_type.is_null() && content_type.as_str() != Some("") {
                                push_warning(
                                    warnings,
                                    format!("{part_path}.contentType"),
                                    "文本 formdata 字段的 contentType 无法转换",
                                );
                            }
                        }
                        if key.is_empty() && value.is_empty() {
                            continue;
                        }
                        parts.push(FormPart::Field {
                            key,
                            value,
                            enabled,
                        });
                    }
                    "file" => {
                        let file_path = match part.get("src") {
                            None | Some(Value::Null) => String::new(),
                            Some(Value::String(text)) => text.clone(),
                            Some(Value::Array(items)) => {
                                let first = items
                                    .iter()
                                    .find_map(Value::as_str)
                                    .unwrap_or("")
                                    .to_string();
                                if items.len() > 1 {
                                    push_warning(
                                        warnings,
                                        format!("{part_path}.src"),
                                        "formdata 多文件仅保留第一个文件路径",
                                    );
                                }
                                first
                            }
                            Some(other) => stringish(
                                other,
                                &format!("{part_path}.src"),
                                warnings,
                                "文件路径",
                            ),
                        };
                        let content_type = match part.get("contentType") {
                            Some(Value::String(text)) if !text.is_empty() => Some(text.clone()),
                            Some(Value::Null) | Some(Value::String(_)) | None => None,
                            Some(other) => Some(stringish(
                                other,
                                &format!("{part_path}.contentType"),
                                warnings,
                                "contentType",
                            )),
                        };
                        parts.push(FormPart::File {
                            key,
                            path: file_path,
                            enabled,
                            content_type,
                        });
                    }
                    other => {
                        push_warning(
                            warnings,
                            format!("{part_path}.type"),
                            format!("不支持的 formdata 部件类型 {other}，已跳过"),
                        );
                    }
                }
            }
            Ok(RequestBody::Multipart { parts })
        }
        "file" => {
            let mut file_path = String::new();
            let mut content_type = obj
                .get("_kitepost_content_type")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            if let Some(file_val) = obj.get("file") {
                match file_val {
                    Value::Object(file_obj) => {
                        file_path = match file_obj.get("src") {
                            None | Some(Value::Null) => String::new(),
                            Some(Value::String(text)) => text.clone(),
                            Some(other) => stringish(
                                other,
                                &format!("{path}.file.src"),
                                warnings,
                                "文件路径",
                            ),
                        };
                        if content_type.is_none() {
                            content_type = match file_obj.get("contentType") {
                                Some(Value::String(text)) if !text.is_empty() => {
                                    Some(text.clone())
                                }
                                Some(Value::Null) | Some(Value::String(_)) | None => None,
                                Some(other) => Some(stringish(
                                    other,
                                    &format!("{path}.file.contentType"),
                                    warnings,
                                    "contentType",
                                )),
                            };
                        }
                    }
                    Value::String(text) => {
                        file_path = text.clone();
                    }
                    Value::Null => {}
                    other => {
                        file_path =
                            stringish(other, &format!("{path}.file"), warnings, "文件路径");
                    }
                }
            }
            Ok(RequestBody::Binary {
                path: file_path,
                content_type,
            })
        }
        "graphql" => {
            push_warning(
                warnings,
                format!("{path}.mode"),
                format!("不支持的请求体模式 {mode}，未导入请求体"),
            );
            Ok(RequestBody::None)
        }
        other => {
            push_warning(
                warnings,
                format!("{path}.mode"),
                format!("不支持的请求体模式 {other}，未导入请求体"),
            );
            Ok(RequestBody::None)
        }
    }
}

fn required_name(
    obj: &Map<String, Value>,
    path: &str,
    label: &str,
) -> Result<String> {
    let name_path = format!("{path}.name");
    match obj.get("name") {
        Some(Value::String(name)) if !name.trim().is_empty() => Ok(name.clone()),
        Some(Value::String(_)) | None | Some(Value::Null) => {
            Err(corrupt(&name_path, format!("{label}缺少名称")))
        }
        Some(other) => {
            Err(corrupt(&name_path, format!("{label}名称不是字符串: {other}")))
        }
    }
}

fn parse_items(
    value: &Value,
    path: &str,
    warnings: &mut Vec<ImportWarning>,
) -> Result<Vec<Item>> {
    let Some(entries) = value.as_array() else {
        return Err(corrupt(path, "item 必须为数组"));
    };
    let mut items = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let item_path = format!("{path}[{index}]");
        let Some(obj) = entry.as_object() else {
            return Err(corrupt(&item_path, "集合条目必须为对象"));
        };
        let item_field = obj.get("item");
        let is_folder = item_field.map_or(false, Value::is_array)
            || (item_field.is_some() && !obj.contains_key("request"));
        if is_folder {
            if let Some(value) = item_field {
                if !value.is_array() {
                    return Err(corrupt(
                        format!("{item_path}.item"),
                        "文件夹的 item 必须为数组",
                    ));
                }
            }
            items.push(Item::Folder(parse_folder(obj, &item_path, warnings)?));
        } else if obj.contains_key("request") {
            items.push(Item::Request(parse_request_item(
                obj, &item_path, warnings,
            )?));
        } else {
            return Err(corrupt(
                &item_path,
                "集合条目既不是文件夹（缺少 item 数组）也不是请求（缺少 request）",
            ));
        }
    }
    Ok(items)
}

fn parse_folder(
    obj: &Map<String, Value>,
    item_path: &str,
    warnings: &mut Vec<ImportWarning>,
) -> Result<Folder> {
    let name = required_name(obj, item_path, "文件夹")?;
    let description = parse_description(
        obj.get("description"),
        &format!("{item_path}.description"),
        warnings,
    );
    let variables = parse_variables(
        obj.get("variable"),
        &format!("{item_path}.variable"),
        warnings,
    )?;
    let auth = parse_auth(obj.get("auth"), &format!("{item_path}.auth"), warnings);
    let scripts = parse_events(obj.get("event"), &format!("{item_path}.event"), warnings)?;
    let items = match obj.get("item") {
        Some(value) => parse_items(value, &format!("{item_path}.item"), warnings)?,
        None => Vec::new(),
    };
    for field in obj.keys() {
        if !matches!(
            field.as_str(),
            "name" | "description" | "item" | "variable" | "auth" | "event"
        ) {
            push_warning(
                warnings,
                format!("{item_path}.{field}"),
                format!("不支持的文件夹字段 {field}，已忽略"),
            );
        }
    }
    Ok(Folder {
        id: Uuid::new_v4(),
        name,
        description,
        variables,
        auth,
        scripts,
        items,
    })
}

fn parse_request_item(
    obj: &Map<String, Value>,
    item_path: &str,
    warnings: &mut Vec<ImportWarning>,
) -> Result<Request> {
    let name = required_name(obj, item_path, "请求")?;
    let item_description = parse_description(
        obj.get("description"),
        &format!("{item_path}.description"),
        warnings,
    );
    let scripts = parse_events(obj.get("event"), &format!("{item_path}.event"), warnings)?;
    if obj.get("response").map_or(false, |v| !v.is_null()) {
        push_warning(
            warnings,
            format!("{item_path}.response"),
            "无法转换已保存的响应示例，已忽略",
        );
    }
    if let Some(behaviors) = obj.get("protocolProfileBehavior") {
        match behaviors.as_object() {
            Some(map) => {
                for key in map.keys() {
                    push_warning(
                        warnings,
                        format!("{item_path}.protocolProfileBehavior.{key}"),
                        format!("不支持的请求行为设置 {key}，已忽略"),
                    );
                }
            }
            None if behaviors.is_null() => {}
            None => push_warning(
                warnings,
                format!("{item_path}.protocolProfileBehavior"),
                "不支持的请求行为设置，已忽略",
            ),
        }
    }
    for field in obj.keys() {
        if !matches!(
            field.as_str(),
            "name"
                | "description"
                | "event"
                | "request"
                | "response"
                | "protocolProfileBehavior"
        ) {
            push_warning(
                warnings,
                format!("{item_path}.{field}"),
                format!("不支持的请求条目字段 {field}，已忽略"),
            );
        }
    }

    let request_path = format!("{item_path}.request");
    let request_value = obj.get("request").cloned().unwrap_or(Value::Null);
    match request_value {
        Value::String(raw) => {
            let (base, query) = parse_url(Some(&Value::String(raw)), &request_path, warnings)?;
            Ok(Request {
                id: Uuid::new_v4(),
                name,
                description: item_description,
                method: HttpMethod::Get,
                url: base,
                query,
                headers: Vec::new(),
                body: RequestBody::None,
                auth: Auth::Inherit,
                scripts,
                timeout_ms: None,
                http_options: None,
            })
        }
        Value::Object(req) => {
            let method = match req.get("method") {
                None | Some(Value::Null) => HttpMethod::Get,
                Some(Value::String(method)) => match method.parse::<HttpMethod>() {
                    Ok(parsed) => parsed,
                    Err(_) => {
                        push_warning(
                            warnings,
                            format!("{request_path}.method"),
                            format!("不支持的 HTTP 方法 {method}，按 GET 处理"),
                        );
                        HttpMethod::Get
                    }
                },
                Some(other) => {
                    push_warning(
                        warnings,
                        format!("{request_path}.method"),
                        format!("HTTP 方法不是字符串（{other}），按 GET 处理"),
                    );
                    HttpMethod::Get
                }
            };
            let (url, query) =
                parse_url(req.get("url"), &format!("{request_path}.url"), warnings)?;
            let headers = parse_param_list(
                req.get("header"),
                &format!("{request_path}.header"),
                warnings,
                "请求头",
            )?;
            let body = parse_body(req.get("body"), &format!("{request_path}.body"), warnings)?;
            let auth = parse_auth(req.get("auth"), &format!("{request_path}.auth"), warnings);
            let request_description = parse_description(
                req.get("description"),
                &format!("{request_path}.description"),
                warnings,
            )
            .or(item_description);
            for field in req.keys() {
                if !matches!(
                    field.as_str(),
                    "method" | "url" | "header" | "body" | "auth" | "description"
                ) {
                    push_warning(
                        warnings,
                        format!("{request_path}.{field}"),
                        format!("不支持的请求字段 {field}，已忽略"),
                    );
                }
            }
            Ok(Request {
                id: Uuid::new_v4(),
                name,
                description: request_description,
                method,
                url,
                query,
                headers,
                body,
                auth,
                scripts,
                timeout_ms: None,
                http_options: None,
            })
        }
        _ => Err(corrupt(
            &request_path,
            "request 必须为对象或 URL 字符串",
        )),
    }
}

fn collection_from_value(value: &Value) -> Result<ImportedCollection> {
    let Some(root) = value.as_object() else {
        return Err(corrupt("$", "集合 JSON 顶层必须为对象"));
    };
    let Some(info) = root.get("info").and_then(Value::as_object) else {
        return Err(corrupt("info", "缺少 info 对象"));
    };
    let name = required_name(info, "info", "集合")?;
    let mut warnings = Vec::new();
    if let Some(schema) = info.get("schema") {
        match schema.as_str() {
            Some(schema) if schema.contains("v2.1") => {}
            Some(schema) => {
                return Err(KitepostError::unsupported(format!(
                    "不支持的 Postman 集合格式: {schema}，仅支持 Collection v2.1"
                ))
                .with_path("info.schema"));
            }
            None if schema.is_null() => {
                push_warning(
                    &mut warnings,
                    "info.schema",
                    "缺少 schema 标识，按 Collection v2.1 解析",
                );
            }
            None => {
                push_warning(
                    &mut warnings,
                    "info.schema",
                    "schema 不是字符串，按 Collection v2.1 解析",
                );
            }
        }
    } else {
        push_warning(
            &mut warnings,
            "info.schema",
            "缺少 schema 标识，按 Collection v2.1 解析",
        );
    }
    for field in info.keys() {
        if !matches!(
            field.as_str(),
            "name" | "description" | "schema" | "_postman_id" | "_exporter_id"
        ) {
            push_warning(
                &mut warnings,
                format!("info.{field}"),
                format!("不支持的 info 字段 {field}，已忽略"),
            );
        }
    }
    let description = parse_description(
        info.get("description"),
        "info.description",
        &mut warnings,
    );
    let Some(items_value) = root.get("item") else {
        return Err(corrupt("item", "缺少 item 数组"));
    };
    let items = parse_items(items_value, "item", &mut warnings)?;
    let variables = parse_variables(root.get("variable"), "variable", &mut warnings)?;
    let auth = parse_auth(root.get("auth"), "auth", &mut warnings);
    let scripts = parse_events(root.get("event"), "event", &mut warnings)?;
    for field in root.keys() {
        if !matches!(
            field.as_str(),
            "info" | "item" | "variable" | "auth" | "event"
        ) {
            push_warning(
                &mut warnings,
                field,
                format!("不支持的集合顶层字段 {field}，已忽略"),
            );
        }
    }
    let collection = Collection {
        id: Uuid::new_v4(),
        name,
        description,
        variables,
        auth,
        scripts,
        items,
    };
    validate_collection(&collection)?;
    Ok(ImportedCollection {
        collection,
        warnings,
    })
}

fn environment_from_value(value: &Value) -> Result<ImportedEnvironment> {
    let Some(root) = value.as_object() else {
        return Err(corrupt("$", "环境 JSON 顶层必须为对象"));
    };
    let mut warnings = Vec::new();
    if let Some(scope) = root.get("_postman_variable_scope") {
        match scope.as_str() {
            Some(scope) if scope.eq_ignore_ascii_case("environment") => {}
            Some(scope) => {
                return Err(KitepostError::unsupported(format!(
                    "仅支持 Postman 环境文件，当前 scope 为 {scope}"
                ))
                .with_path("_postman_variable_scope"));
            }
            None if scope.is_null() => {}
            None => push_warning(
                &mut warnings,
                "_postman_variable_scope",
                "变量范围标识不是字符串，按环境文件解析",
            ),
        }
    }
    let name = required_name(root, "$", "环境")?;
    let Some(values) = root.get("values") else {
        return Err(corrupt("values", "环境文件缺少 values 数组"));
    };
    if !values.is_array() {
        return Err(corrupt("values", "环境文件的 values 必须为数组"));
    }
    let variables = parse_variables(Some(values), "values", &mut warnings)?;
    for field in root.keys() {
        if !matches!(
            field.as_str(),
            "name"
                | "values"
                | "id"
                | "_postman_variable_scope"
                | "_postman_exported_at"
                | "_postman_exported_using"
                | "_exporter_id"
        ) {
            push_warning(
                &mut warnings,
                field,
                format!("不支持的环境字段 {field}，已忽略"),
            );
        }
    }
    let environment = Environment {
        id: Uuid::new_v4(),
        name,
        variables,
    };
    validate_environment(&environment)?;
    Ok(ImportedEnvironment {
        environment,
        warnings,
    })
}

/// Parse a Postman Collection v2.1 JSON document.
pub fn import_collection_json(text: &str) -> Result<ImportedCollection> {
    let value: Value = serde_json::from_str(text)?;
    collection_from_value(&value)
}

/// Parse a Postman environment JSON document.
pub fn import_environment_json(text: &str) -> Result<ImportedEnvironment> {
    let value: Value = serde_json::from_str(text)?;
    environment_from_value(&value)
}

/// Detect whether `text` is a Collection v2.1 or environment document and
/// import it accordingly.
pub fn import_postman_json(text: &str) -> Result<PostmanImport> {
    let value: Value = serde_json::from_str(text)?;
    let Some(root) = value.as_object() else {
        return Err(corrupt("$", "Postman JSON 顶层必须为对象"));
    };
    let looks_like_collection = root.contains_key("info") || root.contains_key("item");
    let looks_like_environment = root.contains_key("values");
    if looks_like_collection && looks_like_environment {
        return Err(corrupt(
            "$",
            "无法确定文档类型：同时包含集合与环境字段",
        ));
    }
    if looks_like_collection {
        collection_from_value(&value).map(PostmanImport::Collection)
    } else if looks_like_environment {
        environment_from_value(&value).map(PostmanImport::Environment)
    } else {
        Err(KitepostError::unsupported(
            "无法识别的 Postman JSON：既不是 Collection v2.1 也不是环境文件",
        ))
    }
}

/// Import a collection and persist it into `workspace`.
///
/// Parsing/validation finishes before anything is written; name conflicts are
/// rejected by [`Workspace::save_collection`] without modifying existing files.
pub fn import_collection_into_workspace(
    workspace: &mut Workspace,
    text: &str,
) -> Result<ImportedCollection> {
    let imported = import_collection_json(text)?;
    workspace.save_collection(imported.collection.clone())?;
    Ok(imported)
}

/// Import an environment and persist it into `workspace`.
///
/// Name conflicts are rejected without modifying existing files.
pub fn import_environment_into_workspace(
    workspace: &mut Workspace,
    text: &str,
) -> Result<ImportedEnvironment> {
    let imported = import_environment_json(text)?;
    workspace.save_environment(imported.environment.clone())?;
    Ok(imported)
}

// ---------------------------------------------------------------------------
// Export
// ---------------------------------------------------------------------------

fn redact_secret_literal(value: &str, redactor: &Redactor) -> String {
    if value.is_empty() || is_variable_reference(value) {
        return value.to_string();
    }
    let redacted = redactor.redact(value);
    if redacted != value {
        return redacted;
    }
    if value.contains("{{") && value.contains("}}") {
        return redacted;
    }
    REDACTED_PLACEHOLDER.to_string()
}

fn sanitize_auth_for_export(auth: &Auth, redactor: &Redactor) -> Auth {
    match auth {
        Auth::Inherit => Auth::Inherit,
        Auth::None => Auth::None,
        Auth::Basic { username, password } => Auth::Basic {
            username: redactor.redact(username),
            password: redact_secret_literal(password, redactor),
        },
        Auth::Bearer { token } => Auth::Bearer {
            token: redact_secret_literal(token, redactor),
        },
        Auth::ApiKey {
            location,
            key,
            value,
        } => Auth::ApiKey {
            location: *location,
            key: redactor.redact(key),
            value: redact_secret_literal(value, redactor),
        },
    }
}

fn sanitize_variables_for_export(variables: &[Variable], redactor: &Redactor) -> Vec<Variable> {
    variables
        .iter()
        .map(|variable| {
            let value = if variable.secret {
                if is_variable_reference(&variable.value) {
                    variable.value.clone()
                } else {
                    String::new()
                }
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

fn sanitize_items_for_export(items: &[Item], redactor: &Redactor) -> Vec<Item> {
    items
        .iter()
        .map(|item| match item {
            Item::Request(request) => Item::Request(redact_request_snapshot(request, redactor)),
            Item::Folder(folder) => Item::Folder(Folder {
                id: folder.id,
                name: redactor.redact(&folder.name),
                description: folder
                    .description
                    .as_ref()
                    .map(|description| redactor.redact(description)),
                variables: sanitize_variables_for_export(&folder.variables, redactor),
                auth: sanitize_auth_for_export(&folder.auth, redactor),
                scripts: sanitize_scripts_for_export(&folder.scripts, redactor),
                items: sanitize_items_for_export(&folder.items, redactor),
            }),
        })
        .collect()
}

fn sanitize_collection_for_export(collection: &Collection, options: ExportOptions) -> Collection {
    if options.include_secrets {
        return collection.clone();
    }
    let mut redactor = Redactor::new();
    redactor.register_collection(collection);
    Collection {
        id: collection.id,
        name: redactor.redact(&collection.name),
        description: collection
            .description
            .as_ref()
            .map(|description| redactor.redact(description)),
        variables: sanitize_variables_for_export(&collection.variables, &redactor),
        auth: sanitize_auth_for_export(&collection.auth, &redactor),
        scripts: sanitize_scripts_for_export(&collection.scripts, &redactor),
        items: sanitize_items_for_export(&collection.items, &redactor),
    }
}

fn sanitize_environment_for_export(
    environment: &Environment,
    options: ExportOptions,
) -> Environment {
    if options.include_secrets {
        return environment.clone();
    }
    let mut redactor = Redactor::new();
    redactor.register_environment(environment);
    Environment {
        id: environment.id,
        name: redactor.redact(&environment.name),
        variables: sanitize_variables_for_export(&environment.variables, &redactor),
    }
}

fn variable_to_collection_value(variable: &Variable) -> Value {
    let mut map = Map::new();
    map.insert("key".into(), json!(variable.key));
    map.insert("value".into(), json!(variable.value));
    map.insert(
        "type".into(),
        json!(if variable.secret { "secret" } else { "default" }),
    );
    if !variable.enabled {
        map.insert("disabled".into(), json!(true));
    }
    Value::Object(map)
}

fn variable_to_environment_value(variable: &Variable) -> Value {
    json!({
        "key": variable.key,
        "value": variable.value,
        "type": if variable.secret { "secret" } else { "default" },
        "enabled": variable.enabled,
    })
}

fn param_to_postman(param: &Param) -> Value {
    let mut map = Map::new();
    map.insert("key".into(), json!(param.key));
    map.insert("value".into(), json!(param.value));
    map.insert("type".into(), json!("text"));
    if !param.enabled {
        map.insert("disabled".into(), json!(true));
    }
    if param.secret {
        map.insert("secret".into(), json!(true));
    }
    Value::Object(map)
}

fn auth_to_value(auth: &Auth) -> Option<Value> {
    match auth {
        Auth::Inherit => None,
        Auth::None => Some(json!({ "type": "noauth" })),
        Auth::Basic { username, password } => Some(json!({
            "type": "basic",
            "basic": [
                {"key": "username", "value": username, "type": "string"},
                {"key": "password", "value": password, "type": "string"},
            ]
        })),
        Auth::Bearer { token } => Some(json!({
            "type": "bearer",
            "bearer": [{"key": "token", "value": token, "type": "string"}]
        })),
        Auth::ApiKey {
            location,
            key,
            value,
        } => Some(json!({
            "type": "apikey",
            "apikey": [
                {"key": "key", "value": key, "type": "string"},
                {"key": "value", "value": value, "type": "string"},
                {"key": "in", "value": location.as_str(), "type": "string"},
            ]
        })),
    }
}

fn events_to_value(scripts: &Scripts) -> Vec<Value> {
    scripts
        .events
        .iter()
        .map(|event| {
            let listen = match event.stage {
                ScriptStage::PreRequest => "prerequest",
                ScriptStage::PostResponse => "test",
            };
            json!({
                "listen": listen,
                "script": {
                    "type": "text/javascript",
                    "exec": [event.code],
                }
            })
        })
        .collect()
}

fn body_to_value(body: &RequestBody) -> Value {
    match body {
        RequestBody::None => json!({ "mode": "none" }),
        RequestBody::Raw {
            content_type,
            text,
        } => {
            let mut map = Map::new();
            map.insert("mode".into(), json!("raw"));
            map.insert("raw".into(), json!(text));
            if !content_type.is_empty() {
                map.insert("_kitepost_content_type".into(), json!(content_type));
                if let Some(language) = content_type_to_language(content_type) {
                    map.insert(
                        "options".into(),
                        json!({ "raw": { "language": language } }),
                    );
                }
            }
            Value::Object(map)
        }
        RequestBody::UrlEncoded { params } => json!({
            "mode": "urlencoded",
            "urlencoded": params.iter().map(param_to_postman).collect::<Vec<_>>(),
        }),
        RequestBody::Multipart { parts } => {
            let items: Vec<Value> = parts
                .iter()
                .map(|part| match part {
                    FormPart::Field {
                        key,
                        value,
                        enabled,
                    } => {
                        let mut map = Map::new();
                        map.insert("key".into(), json!(key));
                        map.insert("value".into(), json!(value));
                        map.insert("type".into(), json!("text"));
                        if !enabled {
                            map.insert("disabled".into(), json!(true));
                        }
                        Value::Object(map)
                    }
                    FormPart::File {
                        key,
                        path,
                        enabled,
                        content_type,
                    } => {
                        let mut map = Map::new();
                        map.insert("key".into(), json!(key));
                        map.insert("type".into(), json!("file"));
                        map.insert("src".into(), json!(path));
                        if let Some(content_type) = content_type {
                            map.insert("contentType".into(), json!(content_type));
                        }
                        if !enabled {
                            map.insert("disabled".into(), json!(true));
                        }
                        Value::Object(map)
                    }
                })
                .collect();
            json!({
                "mode": "formdata",
                "formdata": items,
            })
        }
        RequestBody::Binary { path, content_type } => {
            let mut file_obj = Map::new();
            file_obj.insert("src".into(), json!(path));
            if let Some(ct) = content_type {
                if !ct.is_empty() {
                    file_obj.insert("contentType".into(), json!(ct));
                }
            }
            let mut map = Map::new();
            map.insert("mode".into(), json!("file"));
            map.insert("file".into(), Value::Object(file_obj));
            if let Some(ct) = content_type {
                if !ct.is_empty() {
                    map.insert("_kitepost_content_type".into(), json!(ct));
                }
            }
            Value::Object(map)
        }
    }
}

fn encode_query_part(input: &str) -> String {
    // Keep `{{...}}` readable so variable references survive export.
    const ENCODE_SET: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'~')
        .remove(b'{')
        .remove(b'}')
        .remove(b':')
        .remove(b'/')
        .remove(b'*');
    percent_encoding::utf8_percent_encode(input, ENCODE_SET).to_string()
}

fn url_to_value(request: &Request) -> Value {
    if request.query.is_empty() {
        return json!(request.url);
    }
    let query_values: Vec<Value> = request.query.iter().map(param_to_postman).collect();
    let pairs: Vec<String> = request
        .query
        .iter()
        .filter(|param| param.enabled)
        .map(|param| {
            format!(
                "{}={}",
                encode_query_part(&param.key),
                encode_query_part(&param.value)
            )
        })
        .collect();
    let raw = if pairs.is_empty() {
        request.url.clone()
    } else {
        format!("{}?{}", request.url, pairs.join("&"))
    };
    json!({
        "raw": raw,
        "query": query_values,
    })
}

fn item_to_value(item: &Item) -> Value {
    match item {
        Item::Folder(folder) => {
            let mut map = Map::new();
            map.insert("name".into(), json!(folder.name));
            if let Some(description) = &folder.description {
                map.insert("description".into(), json!(description));
            }
            map.insert(
                "item".into(),
                Value::Array(folder.items.iter().map(item_to_value).collect()),
            );
            if !folder.variables.is_empty() {
                map.insert(
                    "variable".into(),
                    Value::Array(
                        folder
                            .variables
                            .iter()
                            .map(variable_to_collection_value)
                            .collect(),
                    ),
                );
            }
            if let Some(auth) = auth_to_value(&folder.auth) {
                map.insert("auth".into(), auth);
            }
            let events = events_to_value(&folder.scripts);
            if !events.is_empty() {
                map.insert("event".into(), Value::Array(events));
            }
            Value::Object(map)
        }
        Item::Request(request) => {
            let mut request_map = Map::new();
            request_map.insert("method".into(), json!(request.method.as_str()));
            request_map.insert("url".into(), url_to_value(request));
            request_map.insert(
                "header".into(),
                Value::Array(request.headers.iter().map(param_to_postman).collect()),
            );
            request_map.insert("body".into(), body_to_value(&request.body));
            if let Some(auth) = auth_to_value(&request.auth) {
                request_map.insert("auth".into(), auth);
            }
            if let Some(description) = &request.description {
                request_map.insert("description".into(), json!(description));
            }
            let mut item_map = Map::new();
            item_map.insert("name".into(), json!(request.name));
            if let Some(description) = &request.description {
                item_map.insert("description".into(), json!(description));
            }
            let events = events_to_value(&request.scripts);
            if !events.is_empty() {
                item_map.insert("event".into(), Value::Array(events));
            }
            item_map.insert("request".into(), Value::Object(request_map));
            Value::Object(item_map)
        }
    }
}

fn collection_to_value(collection: &Collection) -> Value {
    let mut root = Map::new();
    let mut info = Map::new();
    info.insert("name".into(), json!(collection.name));
    if let Some(description) = &collection.description {
        info.insert("description".into(), json!(description));
    }
    info.insert("schema".into(), json!(POSTMAN_COLLECTION_SCHEMA));
    root.insert("info".into(), Value::Object(info));
    root.insert(
        "item".into(),
        Value::Array(collection.items.iter().map(item_to_value).collect()),
    );
    if !collection.variables.is_empty() {
        root.insert(
            "variable".into(),
            Value::Array(
                collection
                    .variables
                    .iter()
                    .map(variable_to_collection_value)
                    .collect(),
            ),
        );
    }
    if let Some(auth) = auth_to_value(&collection.auth) {
        root.insert("auth".into(), auth);
    }
    let events = events_to_value(&collection.scripts);
    if !events.is_empty() {
        root.insert("event".into(), Value::Array(events));
    }
    Value::Object(root)
}

fn environment_to_value(environment: &Environment) -> Value {
    let mut root = Map::new();
    root.insert("name".into(), json!(environment.name));
    root.insert(
        "values".into(),
        Value::Array(
            environment
                .variables
                .iter()
                .map(variable_to_environment_value)
                .collect(),
        ),
    );
    root.insert("_postman_variable_scope".into(), json!("environment"));
    Value::Object(root)
}

/// Export a collection as Collection v2.1 JSON with secrets redacted (default).
pub fn export_collection_json(collection: &Collection) -> Result<String> {
    export_collection_json_with_options(collection, ExportOptions::default())
}

/// Export a collection as Collection v2.1 JSON.
pub fn export_collection_json_with_options(
    collection: &Collection,
    options: ExportOptions,
) -> Result<String> {
    let sanitized = sanitize_collection_for_export(collection, options);
    Ok(serde_json::to_string_pretty(&collection_to_value(&sanitized))?)
}

/// Export an environment JSON document with secrets redacted (default).
pub fn export_environment_json(environment: &Environment) -> Result<String> {
    export_environment_json_with_options(environment, ExportOptions::default())
}

/// Export an environment JSON document.
pub fn export_environment_json_with_options(
    environment: &Environment,
    options: ExportOptions,
) -> Result<String> {
    let sanitized = sanitize_environment_for_export(environment, options);
    Ok(serde_json::to_string_pretty(
        &environment_to_value(&sanitized),
    )?)
}
