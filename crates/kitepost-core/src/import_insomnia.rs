//! Insomnia v4 (JSON & YAML) importer (R8).
//!
//! Importing is a pure local transformation: scripts are never executed and no
//! network requests are performed. Unsupported Insomnia features (Nunjucks
//! template tags, OAuth2/AWS auth, gRPC/WebSocket resources, Insomnia scripts)
//! are surfaced as structured [`ImportWarning`] entries.
//!
//! When persisting into a [`Workspace`], every generated collection and
//! environment is validated and checked for name conflicts (both internally and
//! against existing workspace items) before a single file is written, ensuring
//! no half-written workspace state on failure.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::Path;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::error::{KitepostError, Result};
use crate::import_detect::parse_json_or_yaml;
pub use crate::import_postman::ImportWarning;
use crate::model::{
    ApiKeyLocation, Auth, Collection, Environment, Folder, FormPart, HttpMethod, Item, Param,
    Request, RequestBody, Scripts, Variable,
};
use crate::store::{validate_collection, validate_environment, Workspace};
use crate::template::extract_path_param_names;

/// Output of parsing an Insomnia v4 export document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportedInsomnia {
    pub collections: Vec<Collection>,
    pub environments: Vec<Environment>,
    pub warnings: Vec<ImportWarning>,
}

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

/// Parse an Insomnia v4 JSON or YAML document without modifying any workspace.
pub fn import_insomnia_text(text: &str) -> Result<ImportedInsomnia> {
    let mut warnings = Vec::new();
    let (root, multi_docs) = parse_json_or_yaml(text, "Insomnia")?;
    if multi_docs {
        push_warning(&mut warnings, "$", "检测到多个 YAML 文档，仅导入第一个文档");
    }
    import_insomnia_value(&root, warnings)
}

/// Read and parse a local Insomnia v4 JSON or YAML file.
pub fn import_insomnia_file(path: impl AsRef<Path>) -> Result<ImportedInsomnia> {
    let path = path.as_ref();
    let text = fs::read_to_string(path).map_err(|err| {
        let mut error = KitepostError::from(err);
        if error.path.is_none() {
            error.path = Some(path.display().to_string());
        }
        error
    })?;
    import_insomnia_text(&text)
}

/// Parse an Insomnia v4 document and atomically persist all generated
/// collections and environments into `workspace`.
///
/// Full validation and duplicate-name pre-checking complete before any file is
/// written; any conflict or invalid structure leaves existing workspace files
/// completely untouched.
pub fn import_insomnia_into_workspace(
    workspace: &mut Workspace,
    text: &str,
) -> Result<ImportedInsomnia> {
    let imported = import_insomnia_text(text)?;
    commit_imported_insomnia(workspace, &imported)?;
    Ok(imported)
}

/// Read a local Insomnia v4 file and persist its collections and environments
/// into `workspace` atomically.
pub fn import_insomnia_file_into_workspace(
    workspace: &mut Workspace,
    path: impl AsRef<Path>,
) -> Result<ImportedInsomnia> {
    let imported = import_insomnia_file(path)?;
    commit_imported_insomnia(workspace, &imported)?;
    Ok(imported)
}

fn commit_imported_insomnia(workspace: &mut Workspace, imported: &ImportedInsomnia) -> Result<()> {
    // 1. Validate every generated collection and environment up front.
    let mut batch_collection_names = HashSet::new();
    for collection in &imported.collections {
        validate_collection(collection)?;
        if !batch_collection_names.insert(collection.name.as_str()) {
            return Err(KitepostError::conflict(format!(
                "Insomnia 导出内存在同名集合: {}",
                collection.name
            )));
        }
        if let Some(existing) = workspace.collection_by_name(&collection.name) {
            return Err(KitepostError::conflict(format!(
                "同名集合已存在: {}（id: {}）",
                collection.name, existing.id
            )));
        }
    }

    let mut batch_env_names = HashSet::new();
    for environment in &imported.environments {
        validate_environment(environment)?;
        if !batch_env_names.insert(environment.name.as_str()) {
            return Err(KitepostError::conflict(format!(
                "Insomnia 导出内存在同名环境: {}",
                environment.name
            )));
        }
        if let Some(existing) = workspace.environment_by_name(&environment.name) {
            return Err(KitepostError::conflict(format!(
                "同名环境已存在: {}（id: {}）",
                environment.name, existing.id
            )));
        }
    }

    // 2. Persist atomically with rollback if an unexpected I/O error occurs mid-batch.
    let mut saved_collections: Vec<Uuid> = Vec::new();
    let mut saved_environments: Vec<Uuid> = Vec::new();

    for collection in &imported.collections {
        if let Err(err) = workspace.save_collection(collection.clone()) {
            for id in saved_collections.into_iter().rev() {
                let _ = workspace.delete_collection(id);
            }
            return Err(err);
        }
        saved_collections.push(collection.id);
    }

    for environment in &imported.environments {
        if let Err(err) = workspace.save_environment(environment.clone()) {
            for id in saved_environments.into_iter().rev() {
                let _ = workspace.delete_environment(id);
            }
            for id in saved_collections.into_iter().rev() {
                let _ = workspace.delete_collection(id);
            }
            return Err(err);
        }
        saved_environments.push(environment.id);
    }

    Ok(())
}

// ---------------------------------------------------------------------------
// Conversion core
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct RawResource<'a> {
    index: usize,
    id: String,
    parent_id: Option<String>,
    kind: String,
    meta_sort_key: f64,
    obj: &'a Map<String, Value>,
}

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

fn import_insomnia_value(
    value: &Value,
    mut warnings: Vec<ImportWarning>,
) -> Result<ImportedInsomnia> {
    let Some(root) = value.as_object() else {
        return Err(corrupt("$", "Insomnia 导出顶层必须为对象"));
    };

    match root.get("_type").and_then(Value::as_str) {
        Some("export") => {}
        Some(other) => {
            return Err(KitepostError::unsupported(format!(
                "不支持的 Insomnia 顶层类型: {other}（期望 export）"
            ))
            .with_path("_type"));
        }
        None => {
            return Err(corrupt("_type", "缺少 Insomnia _type 标识"));
        }
    }

    if let Some(format_ver) = root.get("__export_format") {
        match format_ver.as_i64() {
            Some(4) => {}
            Some(other) => {
                return Err(KitepostError::unsupported(format!(
                    "不支持的 Insomnia 导出版本: v{other}，仅支持 Insomnia v4"
                ))
                .with_path("__export_format"));
            }
            None => {
                push_warning(
                    &mut warnings,
                    "__export_format",
                    "__export_format 不是整数，按 Insomnia v4 解析",
                );
            }
        }
    }

    let Some(raw_resources) = root.get("resources").and_then(Value::as_array) else {
        return Err(corrupt("resources", "缺少 resources 数组"));
    };

    let mut resources: Vec<RawResource<'_>> = Vec::with_capacity(raw_resources.len());
    for (index, item) in raw_resources.iter().enumerate() {
        let path = format!("resources[{index}]");
        let Some(obj) = item.as_object() else {
            push_warning(&mut warnings, path, "资源条目不是对象，已跳过");
            continue;
        };
        let Some(kind) = obj.get("_type").and_then(Value::as_str) else {
            push_warning(
                &mut warnings,
                format!("{path}._type"),
                "资源缺少 _type，已跳过",
            );
            continue;
        };
        let id = obj
            .get("_id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| format!("__anon_{index}"));
        let parent_id = obj
            .get("parentId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let meta_sort_key = obj
            .get("metaSortKey")
            .and_then(Value::as_f64)
            .unwrap_or(index as f64);
        resources.push(RawResource {
            index,
            id,
            parent_id,
            kind: kind.to_string(),
            meta_sort_key,
            obj,
        });
    }

    let mut workspaces: Vec<&RawResource<'_>> = Vec::new();
    let mut folders_by_id: HashMap<&str, &RawResource<'_>> = HashMap::new();
    let mut requests_by_id: HashMap<&str, &RawResource<'_>> = HashMap::new();
    let mut env_resources: Vec<&RawResource<'_>> = Vec::new();
    let mut children_by_parent: HashMap<&str, Vec<&RawResource<'_>>> = HashMap::new();

    for res in &resources {
        match res.kind.as_str() {
            "workspace" => workspaces.push(res),
            "request_group" => {
                folders_by_id.insert(res.id.as_str(), res);
                if let Some(parent) = res.parent_id.as_deref() {
                    children_by_parent.entry(parent).or_default().push(res);
                }
            }
            "request" => {
                requests_by_id.insert(res.id.as_str(), res);
                if let Some(parent) = res.parent_id.as_deref() {
                    children_by_parent.entry(parent).or_default().push(res);
                }
            }
            "environment" => env_resources.push(res),
            "cookie_jar" => {
                push_warning(
                    &mut warnings,
                    format!("resources[{}]", res.index),
                    "Insomnia cookie_jar 不会自动导入（请在 Kitepost Cookie 管理器中单独管理）",
                );
            }
            "api_spec" => {
                push_warning(
                    &mut warnings,
                    format!("resources[{}]", res.index),
                    "Insomnia api_spec 未直接导入（请导出 OpenAPI 文件后使用 OpenAPI 导入）",
                );
            }
            other => {
                push_warning(
                    &mut warnings,
                    format!("resources[{}]", res.index),
                    format!("不支持的 Insomnia 资源类型 {other}，已忽略"),
                );
            }
        }
    }

    for children in children_by_parent.values_mut() {
        children.sort_by(|a, b| {
            a.meta_sort_key
                .total_cmp(&b.meta_sort_key)
                .then_with(|| a.index.cmp(&b.index))
        });
    }

    // Build Collections from workspaces (or fallback collection if requests/folders exist without a workspace).
    let mut collections = Vec::new();
    let mut visited_nodes: HashSet<String> = HashSet::new();

    if workspaces.is_empty() {
        if !folders_by_id.is_empty() || !requests_by_id.is_empty() {
            let mut root_items = Vec::new();
            let mut roots: Vec<&RawResource<'_>> = resources
                .iter()
                .filter(|r| {
                    matches!(r.kind.as_str(), "request_group" | "request")
                        && r.parent_id
                            .as_deref()
                            .is_none_or(|p| !folders_by_id.contains_key(p))
                })
                .collect();
            roots.sort_by(|a, b| {
                a.meta_sort_key
                    .total_cmp(&b.meta_sort_key)
                    .then_with(|| a.index.cmp(&b.index))
            });
            for child in roots {
                if let Some(item) = build_item(
                    child,
                    &children_by_parent,
                    &mut visited_nodes,
                    &mut warnings,
                ) {
                    root_items.push(item);
                }
            }
            let collection = Collection {
                id: Uuid::new_v4(),
                name: "Insomnia 导入集合".to_string(),
                description: None,
                variables: Vec::new(),
                auth: Auth::Inherit,
                scripts: Scripts::new(),
                items: root_items,
            };
            validate_collection(&collection)?;
            collections.push(collection);
        }
    } else {
        for ws in &workspaces {
            let path = format!("resources[{}]", ws.index);
            let name = ws
                .obj
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| corrupt(format!("{path}.name"), "工作区缺少名称"))?
                .to_string();
            let description = non_empty_string(ws.obj.get("description"));
            let mut items = Vec::new();
            if let Some(children) = children_by_parent.get(ws.id.as_str()) {
                for child in children {
                    if let Some(item) = build_item(
                        child,
                        &children_by_parent,
                        &mut visited_nodes,
                        &mut warnings,
                    ) {
                        items.push(item);
                    }
                }
            }
            let collection = Collection {
                id: Uuid::new_v4(),
                name,
                description,
                variables: Vec::new(),
                auth: Auth::Inherit,
                scripts: Scripts::new(),
                items,
            };
            validate_collection(&collection)?;
            collections.push(collection);
        }
    }

    // Attach any orphaned request_groups / requests (broken parentId or cycle).
    let mut orphans: Vec<&RawResource<'_>> = resources
        .iter()
        .filter(|r| {
            matches!(r.kind.as_str(), "request_group" | "request") && !visited_nodes.contains(&r.id)
        })
        .collect();
    orphans.sort_by(|a, b| {
        a.meta_sort_key
            .total_cmp(&b.meta_sort_key)
            .then_with(|| a.index.cmp(&b.index))
    });
    if !orphans.is_empty() {
        if collections.is_empty() {
            collections.push(Collection::new("Insomnia 导入集合"));
        }
        let target = &mut collections[0];
        for orphan in orphans {
            if visited_nodes.contains(&orphan.id) {
                continue;
            }
            push_warning(
                &mut warnings,
                format!("resources[{}].parentId", orphan.index),
                format!(
                    "节点 {} 的 parentId 无效或存在循环，已移至首个集合根目录",
                    orphan.id
                ),
            );
            if let Some(item) = build_item(
                orphan,
                &children_by_parent,
                &mut visited_nodes,
                &mut warnings,
            ) {
                target.items.push(item);
            }
        }
        validate_collection(&collections[0])?;
    }

    // Build Environments (Base Environment + Sub-Environments).
    let environments = build_environments(&env_resources, &workspaces, &mut warnings)?;

    if collections.is_empty() && environments.is_empty() {
        return Err(corrupt(
            "resources",
            "Insomnia 导出文件不包含任何可导入的工作区、请求或环境",
        ));
    }

    Ok(ImportedInsomnia {
        collections,
        environments,
        warnings,
    })
}

fn build_item(
    res: &RawResource<'_>,
    children_by_parent: &HashMap<&str, Vec<&RawResource<'_>>>,
    visited: &mut HashSet<String>,
    warnings: &mut Vec<ImportWarning>,
) -> Option<Item> {
    if !visited.insert(res.id.clone()) {
        push_warning(
            warnings,
            format!("resources[{}]", res.index),
            format!("检测到重复或循环引用的节点 {}，已跳过", res.id),
        );
        return None;
    }

    match res.kind.as_str() {
        "request_group" => {
            let path = format!("resources[{}]", res.index);
            let name = res
                .obj
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("未命名文件夹")
                .to_string();
            let description = non_empty_string(res.obj.get("description"));
            let variables = parse_env_object(
                res.obj.get("environment"),
                res.obj.get("environmentPropertyOrder"),
                &format!("{path}.environment"),
                warnings,
            );
            let auth = parse_auth(
                res.obj.get("authentication"),
                &format!("{path}.authentication"),
                warnings,
            );
            warn_insomnia_scripts(res.obj, &path, warnings);

            let mut items = Vec::new();
            if let Some(children) = children_by_parent.get(res.id.as_str()) {
                for child in children {
                    if let Some(item) = build_item(child, children_by_parent, visited, warnings) {
                        items.push(item);
                    }
                }
            }

            Some(Item::Folder(Folder {
                id: Uuid::new_v4(),
                name,
                description,
                variables,
                auth,
                scripts: Scripts::new(),
                items,
            }))
        }
        "request" => build_request(res, warnings).map(Item::Request),
        _ => None,
    }
}

fn build_request(res: &RawResource<'_>, warnings: &mut Vec<ImportWarning>) -> Option<Request> {
    let path = format!("resources[{}]", res.index);
    let name = res
        .obj
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("未命名请求")
        .to_string();

    let raw_method = res
        .obj
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or("GET");
    let method = match HttpMethod::from_str(raw_method) {
        Ok(m) => m,
        Err(_) => {
            push_warning(
                warnings,
                format!("{path}.method"),
                format!("不支持的 HTTP 方法 {raw_method}，已跳过该请求"),
            );
            return None;
        }
    };

    let raw_url = res.obj.get("url").and_then(Value::as_str).unwrap_or("");
    let url = normalize_insomnia_template(raw_url, &format!("{path}.url"), warnings);
    let description = non_empty_string(res.obj.get("description"));

    let query = parse_insomnia_params(
        res.obj.get("parameters"),
        &format!("{path}.parameters"),
        warnings,
    );
    let headers =
        parse_insomnia_params(res.obj.get("headers"), &format!("{path}.headers"), warnings);
    let mut path_params = parse_insomnia_params(
        res.obj.get("pathParameters"),
        &format!("{path}.pathParameters"),
        warnings,
    );
    // Ensure every `:param` present in the URL appears in path_params.
    for param_name in extract_path_param_names(&url) {
        if !path_params.iter().any(|p| p.key == param_name) {
            path_params.push(Param::new(param_name, ""));
        }
    }

    let body = parse_body(res.obj.get("body"), &format!("{path}.body"), warnings);
    let auth = parse_auth(
        res.obj.get("authentication"),
        &format!("{path}.authentication"),
        warnings,
    );
    warn_insomnia_scripts(res.obj, &path, warnings);

    Some(Request {
        id: Uuid::new_v4(),
        name,
        description,
        method,
        url,
        path_params,
        query,
        headers,
        body,
        auth,
        scripts: Scripts::new(),
        timeout_ms: None,
        http_options: None,
    })
}

fn warn_insomnia_scripts(obj: &Map<String, Value>, path: &str, warnings: &mut Vec<ImportWarning>) {
    for field in ["preRequestScript", "afterResponseScript"] {
        if let Some(code) = obj.get(field).and_then(Value::as_str) {
            if !code.trim().is_empty() {
                push_warning(
                    warnings,
                    format!("{path}.{field}"),
                    format!("Insomnia {field} 脚本不会自动转换或执行，已忽略"),
                );
            }
        }
    }
}

fn parse_insomnia_params(
    value: Option<&Value>,
    path: &str,
    warnings: &mut Vec<ImportWarning>,
) -> Vec<Param> {
    let Some(entries) = value.and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (idx, entry) in entries.iter().enumerate() {
        let item_path = format!("{path}[{idx}]");
        let Some(obj) = entry.as_object() else {
            push_warning(warnings, item_path, "参数项不是对象，已跳过");
            continue;
        };
        let key = obj
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let raw_val = obj.get("value").and_then(Value::as_str).unwrap_or("");
        let value = normalize_insomnia_template(raw_val, &format!("{item_path}.value"), warnings);
        let disabled = obj
            .get("disabled")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if key.is_empty() && value.is_empty() {
            continue;
        }
        out.push(Param {
            key,
            value,
            enabled: !disabled,
            secret: false,
        });
    }
    out
}

fn parse_body(value: Option<&Value>, path: &str, warnings: &mut Vec<ImportWarning>) -> RequestBody {
    let Some(obj) = value.and_then(Value::as_object) else {
        return RequestBody::None;
    };
    if obj.is_empty() {
        return RequestBody::None;
    }

    let mime = obj
        .get("mimeType")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();

    if mime.eq_ignore_ascii_case("application/x-www-form-urlencoded") {
        let params = parse_insomnia_params(obj.get("params"), &format!("{path}.params"), warnings);
        return RequestBody::UrlEncoded { params };
    }

    if mime.eq_ignore_ascii_case("multipart/form-data") {
        let mut parts = Vec::new();
        if let Some(entries) = obj.get("params").and_then(Value::as_array) {
            for (idx, entry) in entries.iter().enumerate() {
                let item_path = format!("{path}.params[{idx}]");
                let Some(param_obj) = entry.as_object() else {
                    push_warning(warnings, item_path, "multipart 字段不是对象，已跳过");
                    continue;
                };
                let key = param_obj
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let enabled = !param_obj
                    .get("disabled")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                let is_file = param_obj
                    .get("type")
                    .and_then(Value::as_str)
                    .is_some_and(|t| t.eq_ignore_ascii_case("file"))
                    || param_obj
                        .get("fileName")
                        .and_then(Value::as_str)
                        .is_some_and(|f| !f.trim().is_empty());
                if is_file {
                    let file_path = param_obj
                        .get("fileName")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    parts.push(FormPart::File {
                        key,
                        path: file_path,
                        enabled,
                        content_type: None,
                    });
                } else {
                    let raw_val = param_obj.get("value").and_then(Value::as_str).unwrap_or("");
                    let val = normalize_insomnia_template(
                        raw_val,
                        &format!("{item_path}.value"),
                        warnings,
                    );
                    parts.push(FormPart::Field {
                        key,
                        value: val,
                        enabled,
                    });
                }
            }
        }
        return RequestBody::Multipart { parts };
    }

    if let Some(file_name) = obj
        .get("fileName")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return RequestBody::Binary {
            path: file_name.to_string(),
            content_type: if mime.is_empty() {
                None
            } else {
                Some(mime.to_string())
            },
        };
    }

    if let Some(raw_text) = obj.get("text").and_then(Value::as_str) {
        if mime.eq_ignore_ascii_case("application/graphql") {
            push_warning(
                warnings,
                format!("{path}.mimeType"),
                "Insomnia GraphQL 请求体已按 Raw application/json 文本导入",
            );
            let text = normalize_insomnia_template(raw_text, &format!("{path}.text"), warnings);
            return RequestBody::Raw {
                content_type: "application/json".to_string(),
                text,
            };
        }
        let text = normalize_insomnia_template(raw_text, &format!("{path}.text"), warnings);
        let content_type = if mime.is_empty() {
            "text/plain".to_string()
        } else {
            mime.to_string()
        };
        return RequestBody::Raw { content_type, text };
    }

    if !mime.is_empty() {
        push_warning(
            warnings,
            path,
            format!("未能映射 Insomnia 请求体类型 {mime}，已按空请求体处理"),
        );
    }
    RequestBody::None
}

fn parse_auth(value: Option<&Value>, path: &str, warnings: &mut Vec<ImportWarning>) -> Auth {
    let Some(obj) = value.and_then(Value::as_object) else {
        return Auth::Inherit;
    };
    if obj.is_empty() {
        return Auth::Inherit;
    }
    if obj
        .get("disabled")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return Auth::None;
    }
    let Some(auth_type) = obj.get("type").and_then(Value::as_str) else {
        return Auth::Inherit;
    };
    match auth_type.to_ascii_lowercase().as_str() {
        "none" => Auth::None,
        "basic" => {
            let username = normalize_insomnia_template(
                obj.get("username").and_then(Value::as_str).unwrap_or(""),
                &format!("{path}.username"),
                warnings,
            );
            let password = normalize_insomnia_template(
                obj.get("password").and_then(Value::as_str).unwrap_or(""),
                &format!("{path}.password"),
                warnings,
            );
            Auth::Basic { username, password }
        }
        "bearer" => {
            if let Some(prefix) = obj
                .get("prefix")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|p| !p.is_empty() && !p.eq_ignore_ascii_case("bearer"))
            {
                push_warning(
                    warnings,
                    format!("{path}.prefix"),
                    format!("自定义 Bearer 前缀 {prefix:?} 未保留，按标准 Bearer 鉴权导入"),
                );
            }
            let token = normalize_insomnia_template(
                obj.get("token").and_then(Value::as_str).unwrap_or(""),
                &format!("{path}.token"),
                warnings,
            );
            Auth::Bearer { token }
        }
        "apikey" => {
            let key = normalize_insomnia_template(
                obj.get("key").and_then(Value::as_str).unwrap_or(""),
                &format!("{path}.key"),
                warnings,
            );
            let value = normalize_insomnia_template(
                obj.get("value").and_then(Value::as_str).unwrap_or(""),
                &format!("{path}.value"),
                warnings,
            );
            let location = match obj.get("addTo").and_then(Value::as_str) {
                Some(loc)
                    if loc.eq_ignore_ascii_case("queryParams")
                        || loc.eq_ignore_ascii_case("query") =>
                {
                    ApiKeyLocation::Query
                }
                _ => ApiKeyLocation::Header,
            };
            Auth::ApiKey {
                location,
                key,
                value,
            }
        }
        other => {
            push_warning(
                warnings,
                format!("{path}.type"),
                format!("不支持的 Insomnia 鉴权方式 {other}，已回退为继承鉴权"),
            );
            Auth::Inherit
        }
    }
}

fn build_environments(
    env_resources: &[&RawResource<'_>],
    workspaces: &[&RawResource<'_>],
    warnings: &mut Vec<ImportWarning>,
) -> Result<Vec<Environment>> {
    let workspace_ids: HashSet<&str> = workspaces.iter().map(|ws| ws.id.as_str()).collect();
    let workspace_names: HashMap<&str, String> = workspaces
        .iter()
        .filter_map(|ws| {
            ws.obj
                .get("name")
                .and_then(Value::as_str)
                .map(|n| (ws.id.as_str(), n.trim().to_string()))
        })
        .collect();

    let env_by_id: HashMap<&str, &RawResource<'_>> =
        env_resources.iter().map(|e| (e.id.as_str(), *e)).collect();

    let mut base_envs: Vec<&RawResource<'_>> = Vec::new();
    let mut sub_envs: Vec<&RawResource<'_>> = Vec::new();
    for env in env_resources {
        let parent = env.parent_id.as_deref();
        if parent.is_some_and(|p| env_by_id.contains_key(p)) {
            sub_envs.push(*env);
        } else {
            base_envs.push(*env);
        }
    }

    base_envs.sort_by(|a, b| {
        a.meta_sort_key
            .total_cmp(&b.meta_sort_key)
            .then_with(|| a.index.cmp(&b.index))
    });
    sub_envs.sort_by(|a, b| {
        a.meta_sort_key
            .total_cmp(&b.meta_sort_key)
            .then_with(|| a.index.cmp(&b.index))
    });

    // Parse variables for each base environment keyed by its Insomnia _id.
    let mut base_vars_by_id: HashMap<&str, Vec<Variable>> = HashMap::new();
    let mut sub_env_count_by_base: HashMap<&str, usize> = HashMap::new();
    for sub in &sub_envs {
        if let Some(parent) = sub.parent_id.as_deref() {
            *sub_env_count_by_base.entry(parent).or_insert(0) += 1;
        }
    }

    let mut out = Vec::new();
    let multiple_workspaces = workspaces.len() > 1;

    for base in &base_envs {
        let path = format!("resources[{}]", base.index);
        let vars = parse_env_object(
            base.obj.get("data"),
            base.obj.get("dataPropertyOrder"),
            &format!("{path}.data"),
            warnings,
        );
        base_vars_by_id.insert(base.id.as_str(), vars.clone());

        let has_subs = sub_env_count_by_base
            .get(base.id.as_str())
            .copied()
            .unwrap_or(0)
            > 0;
        // Skip completely empty auto-generated Base Environment when sub-environments exist.
        if vars.is_empty() && has_subs {
            continue;
        }
        if vars.is_empty()
            && base
                .parent_id
                .as_deref()
                .is_some_and(|p| workspace_ids.contains(p))
        {
            continue;
        }
        let raw_name = base
            .obj
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Base Environment");
        let name = if multiple_workspaces {
            if let Some(ws_name) = base
                .parent_id
                .as_deref()
                .and_then(|p| workspace_names.get(p))
            {
                format!("{ws_name} / {raw_name}")
            } else {
                raw_name.to_string()
            }
        } else {
            raw_name.to_string()
        };
        let env = Environment {
            id: Uuid::new_v4(),
            name,
            variables: vars,
        };
        validate_environment(&env)?;
        out.push(env);
    }

    for sub in &sub_envs {
        let path = format!("resources[{}]", sub.index);
        let sub_vars = parse_env_object(
            sub.obj.get("data"),
            sub.obj.get("dataPropertyOrder"),
            &format!("{path}.data"),
            warnings,
        );
        let merged_vars = if let Some(parent_id) = sub.parent_id.as_deref() {
            merge_inherited_variables(
                base_vars_by_id
                    .get(parent_id)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]),
                sub_vars,
            )
        } else {
            sub_vars
        };

        let name = sub
            .obj
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| corrupt(format!("{path}.name"), "子环境缺少名称"))?
            .to_string();

        let env = Environment {
            id: Uuid::new_v4(),
            name,
            variables: merged_vars,
        };
        validate_environment(&env)?;
        out.push(env);
    }

    Ok(out)
}

fn merge_inherited_variables(base: &[Variable], overrides: Vec<Variable>) -> Vec<Variable> {
    let mut result: Vec<Variable> = base.to_vec();
    for var in overrides {
        if let Some(existing) = result.iter_mut().find(|v| v.key == var.key) {
            *existing = var;
        } else {
            result.push(var);
        }
    }
    result
}

fn parse_env_object(
    data: Option<&Value>,
    order_hint: Option<&Value>,
    path: &str,
    warnings: &mut Vec<ImportWarning>,
) -> Vec<Variable> {
    let Some(obj) = data.and_then(Value::as_object) else {
        return Vec::new();
    };
    let ordered_keys = collect_ordered_keys(obj, order_hint);
    let mut out = Vec::new();
    for key in ordered_keys {
        if let Some(val) = obj.get(&key) {
            flatten_env_value(&key, val, &format!("{path}.{key}"), warnings, &mut out);
        }
    }
    out
}

fn collect_ordered_keys(obj: &Map<String, Value>, order_hint: Option<&Value>) -> Vec<String> {
    let mut ordered = Vec::with_capacity(obj.len());
    let mut seen = HashSet::new();
    if let Some(arr) = order_hint
        .and_then(Value::as_object)
        .and_then(|o| o.get("&"))
        .and_then(Value::as_array)
    {
        for item in arr {
            if let Some(k) = item.as_str() {
                if obj.contains_key(k) && seen.insert(k.to_string()) {
                    ordered.push(k.to_string());
                }
            }
        }
    }
    let mut remaining: Vec<String> = obj.keys().filter(|k| !seen.contains(*k)).cloned().collect();
    remaining.sort();
    ordered.extend(remaining);
    ordered
}

fn flatten_env_value(
    prefix: &str,
    value: &Value,
    path: &str,
    warnings: &mut Vec<ImportWarning>,
    out: &mut Vec<Variable>,
) {
    if prefix.trim().is_empty() {
        return;
    }
    match value {
        Value::Object(map) => {
            let sorted: BTreeMap<&String, &Value> = map.iter().collect();
            for (k, v) in sorted {
                let next_key = format!("{prefix}.{k}");
                flatten_env_value(&next_key, v, &format!("{path}.{k}"), warnings, out);
            }
        }
        Value::String(text) => {
            let normalized = normalize_insomnia_template(text, path, warnings);
            out.push(Variable::new(prefix, normalized));
        }
        Value::Null => {
            out.push(Variable::new(prefix, ""));
        }
        Value::Bool(b) => {
            out.push(Variable::new(prefix, b.to_string()));
        }
        Value::Number(n) => {
            out.push(Variable::new(prefix, n.to_string()));
        }
        Value::Array(_) => {
            out.push(Variable::new(prefix, value.to_string()));
        }
    }
}

/// Normalize Insomnia `{{ _.var }}` / `{{ var }}` references into Kitepost
/// `{{var}}` syntax and record [`ImportWarning`]s for Nunjucks `{% ... %}`
/// plugin tags or unsupported filters/expressions.
fn normalize_insomnia_template(
    input: &str,
    path: &str,
    warnings: &mut Vec<ImportWarning>,
) -> String {
    if input.contains("{%") && input.contains("%}") {
        push_warning(
            warnings,
            path,
            "包含 Insomnia Nunjucks 模板标签 {% ... %}，无法自动等价映射，已保留原文",
        );
    }

    if !input.contains("{{") {
        return input.to_string();
    }

    let mut out = String::with_capacity(input.len());
    let mut cursor = 0usize;
    while let Some(rel_start) = input[cursor..].find("{{") {
        let start = cursor + rel_start;
        out.push_str(&input[cursor..start]);
        let after_open = start + 2;
        if let Some(rel_end) = input[after_open..].find("}}") {
            let end = after_open + rel_end;
            let raw_expr = &input[after_open..end];
            let trimmed = raw_expr.trim();
            let stripped = trimmed.strip_prefix("_.").unwrap_or(trimmed).trim();

            if is_simple_var_name(stripped) {
                out.push_str("{{");
                out.push_str(stripped);
                out.push_str("}}");
            } else {
                push_warning(
                    warnings,
                    path,
                    format!("包含不支持的 Insomnia 模板表达式 {{{{{trimmed}}}}}，已保留原文"),
                );
                out.push_str(&input[start..end + 2]);
            }
            cursor = end + 2;
        } else {
            out.push_str(&input[start..]);
            cursor = input.len();
            break;
        }
    }
    if cursor < input.len() {
        out.push_str(&input[cursor..]);
    }
    out
}

fn is_simple_var_name(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-' | '$'))
}

fn non_empty_string(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}
