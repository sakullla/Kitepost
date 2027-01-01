//! Redacted Markdown API documentation exporter (R8).
//!
//! Exports a [`Collection`] or a single [`Folder`] within a collection into
//! structured, Git-ready Markdown documentation containing:
//! - Title & description
//! - Table of contents with GitHub-compatible anchors
//! - Collection/folder variables summary
//! - Nested folder sections and per-request documentation (method, URL,
//!   description, effective auth, path/query parameters, headers, request body
//!   and optional cURL example)
//!
//! By default (`include_secrets = false`), every registered secret, secret
//! parameter/variable, auth credential and cookie/authorization header literal
//! is redacted while `{{variable}}` template references remain readable.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::auth::resolve_auth;
use crate::curl::{export_curl_with_context, CurlExportOptions};
use crate::error::{KitepostError, Result};
use crate::model::{
    ApiKeyLocation, Auth, Collection, Folder, FormPart, Item, Param, Request, RequestBody, Variable,
};
use crate::redact::{
    is_sensitive_header_name, is_variable_reference, redact_sensitive_header_value,
    sanitize_auth_for_export, sanitize_collection_for_export, sanitize_request_for_export,
    Redactor, REDACTED_PLACEHOLDER,
};

fn default_true() -> bool {
    true
}

/// Options controlling Markdown API documentation export.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MarkdownExportOptions {
    /// Include a cURL example block for each request. Defaults to `true`.
    #[serde(default = "default_true")]
    pub include_curl: bool,
    /// Include a Table of Contents section. Defaults to `true`.
    #[serde(default = "default_true")]
    pub include_toc: bool,
    /// Include disabled parameters/headers (labelled as disabled). Defaults to `false`.
    #[serde(default)]
    pub include_disabled: bool,
    /// Export secret values verbatim instead of redacting. Defaults to `false`.
    #[serde(default)]
    pub include_secrets: bool,
}

impl Default for MarkdownExportOptions {
    fn default() -> Self {
        Self {
            include_curl: true,
            include_toc: true,
            include_disabled: false,
            include_secrets: false,
        }
    }
}

#[derive(Debug, Clone)]
struct TocEntry {
    depth: usize,
    title: String,
    anchor: String,
}

#[derive(Default)]
struct AnchorRegistry {
    counts: HashMap<String, usize>,
}

impl AnchorRegistry {
    fn next_anchor(&mut self, heading: &str) -> String {
        let base = github_slug(heading);
        let count = self.counts.entry(base.clone()).or_insert(0);
        let anchor = if *count == 0 {
            base
        } else {
            format!("{base}-{count}")
        };
        *count += 1;
        anchor
    }
}

/// Export a full [`Collection`] as Markdown API documentation.
pub fn export_collection_markdown(
    collection: &Collection,
    extra_redactor: Option<&Redactor>,
    options: MarkdownExportOptions,
) -> String {
    let redactor = build_effective_redactor(collection, extra_redactor);
    let working = if options.include_secrets {
        collection.clone()
    } else {
        sanitize_collection_for_export(collection, Some(&redactor))
    };

    let show_collection_vars = has_visible_variables(&working.variables, options.include_disabled);
    let mut toc = Vec::new();
    let mut anchors = AnchorRegistry::default();
    if options.include_toc {
        let _ = anchors.next_anchor("目录");
    }
    if show_collection_vars {
        let _ = anchors.next_anchor("集合变量");
    }
    collect_toc_items(&working.items, 0, &mut anchors, &mut toc);

    let mut out = String::new();
    out.push_str(&format!("# {}\n\n", working.name));
    if let Some(desc) = working
        .description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        out.push_str(desc);
        out.push_str("\n\n");
    }

    if options.include_toc && !toc.is_empty() {
        out.push_str("## 目录\n\n");
        for entry in &toc {
            let indent = "  ".repeat(entry.depth);
            out.push_str(&format!("{indent}- [{}](#{})\n", entry.title, entry.anchor));
        }
        out.push('\n');
    }

    if show_collection_vars {
        out.push_str("## 集合变量\n\n");
        render_variables_table(&mut out, &working.variables, options);
    }

    let mut folder_chain: Vec<&Folder> = Vec::new();
    render_items(
        &mut out,
        &working,
        &working.items,
        &mut folder_chain,
        2,
        &redactor,
        options,
    );

    out.trim_end().to_string() + "\n"
}

/// Export a single [`Folder`] inside `collection` as Markdown API documentation.
///
/// Ancestor folders and collection settings are still consulted so inherited
/// authentication and secret redaction remain accurate.
pub fn export_folder_markdown(
    collection: &Collection,
    folder_id: Uuid,
    extra_redactor: Option<&Redactor>,
    options: MarkdownExportOptions,
) -> Result<String> {
    let redactor = build_effective_redactor(collection, extra_redactor);
    let working = if options.include_secrets {
        collection.clone()
    } else {
        sanitize_collection_for_export(collection, Some(&redactor))
    };

    let mut ancestors: Vec<&Folder> = Vec::new();
    let Some(folder) = find_folder_with_ancestors(&working.items, folder_id, &mut ancestors) else {
        return Err(KitepostError::not_found(format!(
            "集合 {} 中不存在文件夹: {folder_id}",
            collection.name
        )));
    };

    let show_folder_vars = has_visible_variables(&folder.variables, options.include_disabled);
    let mut toc = Vec::new();
    let mut anchors = AnchorRegistry::default();
    if options.include_toc {
        let _ = anchors.next_anchor("目录");
    }
    if show_folder_vars {
        let _ = anchors.next_anchor("文件夹变量");
    }
    collect_toc_items(&folder.items, 0, &mut anchors, &mut toc);

    let mut out = String::new();
    let mut breadcrumb: Vec<&str> = vec![working.name.as_str()];
    for ancestor in &ancestors {
        breadcrumb.push(ancestor.name.as_str());
    }
    breadcrumb.push(folder.name.as_str());
    out.push_str(&format!("# {}\n\n", breadcrumb.join(" / ")));

    if let Some(desc) = folder
        .description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        out.push_str(desc);
        out.push_str("\n\n");
    }

    if options.include_toc && !toc.is_empty() {
        out.push_str("## 目录\n\n");
        for entry in &toc {
            let indent = "  ".repeat(entry.depth);
            out.push_str(&format!("{indent}- [{}](#{})\n", entry.title, entry.anchor));
        }
        out.push('\n');
    }

    if show_folder_vars {
        out.push_str("## 文件夹变量\n\n");
        render_variables_table(&mut out, &folder.variables, options);
    }

    let mut folder_chain = ancestors;
    folder_chain.push(folder);
    render_items(
        &mut out,
        &working,
        &folder.items,
        &mut folder_chain,
        2,
        &redactor,
        options,
    );

    Ok(out.trim_end().to_string() + "\n")
}

// ---------------------------------------------------------------------------
// Rendering helpers
// ---------------------------------------------------------------------------

fn build_effective_redactor(collection: &Collection, extra: Option<&Redactor>) -> Redactor {
    let mut redactor = extra.cloned().unwrap_or_default();
    redactor.register_collection(collection);
    redactor.register_url_encoded_variants_for_existing();
    redactor
}

fn find_folder_with_ancestors<'a>(
    items: &'a [Item],
    target_id: Uuid,
    ancestors: &mut Vec<&'a Folder>,
) -> Option<&'a Folder> {
    for item in items {
        if let Item::Folder(folder) = item {
            if folder.id == target_id {
                return Some(folder);
            }
            ancestors.push(folder);
            if let Some(found) = find_folder_with_ancestors(&folder.items, target_id, ancestors) {
                return Some(found);
            }
            ancestors.pop();
        }
    }
    None
}

fn collect_toc_items(
    items: &[Item],
    depth: usize,
    anchors: &mut AnchorRegistry,
    toc: &mut Vec<TocEntry>,
) {
    for item in items {
        match item {
            Item::Folder(folder) => {
                let anchor = anchors.next_anchor(&folder.name);
                toc.push(TocEntry {
                    depth,
                    title: folder.name.clone(),
                    anchor,
                });
                collect_toc_items(&folder.items, depth + 1, anchors, toc);
            }
            Item::Request(request) => {
                let heading = format!("{} {}", request.method.as_str(), request.name);
                let anchor = anchors.next_anchor(&heading);
                toc.push(TocEntry {
                    depth,
                    title: heading,
                    anchor,
                });
            }
        }
    }
}

fn render_items<'a>(
    out: &mut String,
    collection: &'a Collection,
    items: &'a [Item],
    folder_chain: &mut Vec<&'a Folder>,
    heading_level: usize,
    redactor: &Redactor,
    options: MarkdownExportOptions,
) {
    for item in items {
        match item {
            Item::Folder(folder) => {
                let hashes = "#".repeat(heading_level.min(6));
                out.push_str(&format!("{hashes} {}\n\n", folder.name));
                if let Some(desc) = folder
                    .description
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    out.push_str(desc);
                    out.push_str("\n\n");
                }
                if has_visible_variables(&folder.variables, options.include_disabled) {
                    render_variables_table(out, &folder.variables, options);
                }
                folder_chain.push(folder);
                render_items(
                    out,
                    collection,
                    &folder.items,
                    folder_chain,
                    (heading_level + 1).min(6),
                    redactor,
                    options,
                );
                folder_chain.pop();
            }
            Item::Request(request) => {
                render_request(
                    out,
                    collection,
                    folder_chain,
                    request,
                    heading_level,
                    redactor,
                    options,
                );
            }
        }
    }
}

fn render_request(
    out: &mut String,
    collection: &Collection,
    folder_chain: &[&Folder],
    request: &Request,
    heading_level: usize,
    redactor: &Redactor,
    options: MarkdownExportOptions,
) {
    let hashes = "#".repeat(heading_level.min(6));
    let sub_hashes = "#".repeat((heading_level + 1).min(6));

    let raw_effective_auth = resolve_auth(collection, folder_chain, request);
    let effective_auth = if options.include_secrets {
        raw_effective_auth
    } else {
        sanitize_auth_for_export(&raw_effective_auth, redactor)
    };
    let safe_request = if options.include_secrets {
        request.clone()
    } else {
        sanitize_request_for_export(request, redactor)
    };

    out.push_str(&format!(
        "{hashes} {} {}\n\n",
        safe_request.method.as_str(),
        safe_request.name
    ));
    out.push_str(&format!(
        "**`{}`** `{}`\n\n",
        safe_request.method.as_str(),
        escape_inline_code(&safe_request.url)
    ));

    if let Some(desc) = safe_request
        .description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        out.push_str(desc);
        out.push_str("\n\n");
    }

    if let Some(auth_summary) = format_auth_summary(&effective_auth) {
        out.push_str(&format!("**鉴权**: {auth_summary}\n\n"));
    }

    let path_params = filter_params(&safe_request.path_params, options.include_disabled);
    if !path_params.is_empty() {
        out.push_str(&format!("{sub_hashes} 路径参数\n\n"));
        render_params_table(out, &path_params, options, false, redactor);
    }

    let query_params = filter_params(&safe_request.query, options.include_disabled);
    if !query_params.is_empty() {
        out.push_str(&format!("{sub_hashes} 查询参数\n\n"));
        render_params_table(out, &query_params, options, false, redactor);
    }

    let headers = filter_params(&safe_request.headers, options.include_disabled);
    if !headers.is_empty() {
        out.push_str(&format!("{sub_hashes} 请求头\n\n"));
        render_params_table(out, &headers, options, true, redactor);
    }

    render_body(out, &safe_request.body, &sub_hashes, options);

    if options.include_curl {
        let curl_cmd = export_curl_with_context(
            &safe_request,
            &effective_auth,
            redactor,
            CurlExportOptions {
                redact_secrets: !options.include_secrets,
            },
        );
        out.push_str(&format!("{sub_hashes} cURL 示例\n\n"));
        write_fenced_block(out, "bash", &curl_cmd);
    }
}

fn has_visible_variables(variables: &[Variable], include_disabled: bool) -> bool {
    variables.iter().any(|v| include_disabled || v.enabled)
}

fn render_variables_table(
    out: &mut String,
    variables: &[Variable],
    options: MarkdownExportOptions,
) {
    let visible: Vec<&Variable> = variables
        .iter()
        .filter(|v| options.include_disabled || v.enabled)
        .collect();
    if visible.is_empty() {
        return;
    }
    out.push_str("| 变量名 | 值 | 敏感 |\n");
    out.push_str("| --- | --- | --- |\n");
    for var in visible {
        let display_val = if !options.include_secrets
            && var.secret
            && !var.value.is_empty()
            && !is_variable_reference(&var.value)
        {
            REDACTED_PLACEHOLDER
        } else {
            var.value.as_str()
        };
        let secret_flag = if var.secret { "是" } else { "否" };
        out.push_str(&format!(
            "| `{}` | `{}` | {} |\n",
            escape_table_cell(&var.key),
            escape_table_cell(display_val),
            secret_flag
        ));
    }
    out.push('\n');
}

fn filter_params(params: &[Param], include_disabled: bool) -> Vec<&Param> {
    params
        .iter()
        .filter(|p| (include_disabled || p.enabled) && (!p.key.is_empty() || !p.value.is_empty()))
        .collect()
}

fn render_params_table(
    out: &mut String,
    params: &[&Param],
    options: MarkdownExportOptions,
    is_header: bool,
    redactor: &Redactor,
) {
    if options.include_disabled {
        out.push_str("| 名称 | 值 | 状态 |\n");
        out.push_str("| --- | --- | --- |\n");
    } else {
        out.push_str("| 名称 | 值 |\n");
        out.push_str("| --- | --- |\n");
    }
    for param in params {
        let display_val =
            if !options.include_secrets && is_header && is_sensitive_header_name(&param.key) {
                redact_sensitive_header_value(&param.key, &param.value, redactor)
            } else if !options.include_secrets
                && param.secret
                && !param.value.is_empty()
                && !is_variable_reference(&param.value)
            {
                REDACTED_PLACEHOLDER.to_string()
            } else {
                param.value.clone()
            };
        if options.include_disabled {
            let status = if param.enabled { "启用" } else { "禁用" };
            out.push_str(&format!(
                "| `{}` | `{}` | {} |\n",
                escape_table_cell(&param.key),
                escape_table_cell(&display_val),
                status
            ));
        } else {
            out.push_str(&format!(
                "| `{}` | `{}` |\n",
                escape_table_cell(&param.key),
                escape_table_cell(&display_val)
            ));
        }
    }
    out.push('\n');
}

fn render_body(
    out: &mut String,
    body: &RequestBody,
    sub_hashes: &str,
    options: MarkdownExportOptions,
) {
    match body {
        RequestBody::None => {}
        RequestBody::Raw { content_type, text } => {
            if text.is_empty() && content_type.is_empty() {
                return;
            }
            if content_type.is_empty() {
                out.push_str(&format!("{sub_hashes} 请求体\n\n"));
            } else {
                out.push_str(&format!(
                    "{sub_hashes} 请求体 (`{}`)\n\n",
                    escape_inline_code(content_type)
                ));
            }
            let lang = infer_code_fence_lang(content_type);
            write_fenced_block(out, lang, text);
        }
        RequestBody::UrlEncoded { params } => {
            let visible = filter_params(params, options.include_disabled);
            if visible.is_empty() {
                return;
            }
            out.push_str(&format!(
                "{sub_hashes} 请求体 (`application/x-www-form-urlencoded`)\n\n"
            ));
            out.push_str("| 字段 | 值 |\n");
            out.push_str("| --- | --- |\n");
            for param in visible {
                out.push_str(&format!(
                    "| `{}` | `{}` |\n",
                    escape_table_cell(&param.key),
                    escape_table_cell(&param.value)
                ));
            }
            out.push('\n');
        }
        RequestBody::Multipart { parts } => {
            let visible: Vec<&FormPart> = parts
                .iter()
                .filter(|p| options.include_disabled || p.is_enabled())
                .collect();
            if visible.is_empty() {
                return;
            }
            out.push_str(&format!("{sub_hashes} 请求体 (`multipart/form-data`)\n\n"));
            out.push_str("| 字段 | 类型 | 值 / 文件路径 |\n");
            out.push_str("| --- | --- | --- |\n");
            for part in visible {
                match part {
                    FormPart::Field { key, value, .. } => {
                        out.push_str(&format!(
                            "| `{}` | field | `{}` |\n",
                            escape_table_cell(key),
                            escape_table_cell(value)
                        ));
                    }
                    FormPart::File {
                        key,
                        path,
                        content_type,
                        ..
                    } => {
                        let detail = match content_type {
                            Some(ct) if !ct.is_empty() => format!("{path} ({ct})"),
                            _ => path.clone(),
                        };
                        out.push_str(&format!(
                            "| `{}` | file | `{}` |\n",
                            escape_table_cell(key),
                            escape_table_cell(&detail)
                        ));
                    }
                }
            }
            out.push('\n');
        }
        RequestBody::Binary { path, content_type } => {
            out.push_str(&format!("{sub_hashes} 请求体 (Binary)\n\n"));
            let ct = content_type
                .as_deref()
                .unwrap_or("application/octet-stream");
            out.push_str(&format!(
                "- 文件: `{}`\n- Content-Type: `{}`\n\n",
                escape_inline_code(path),
                escape_inline_code(ct)
            ));
        }
    }
}

fn format_auth_summary(auth: &Auth) -> Option<String> {
    match auth {
        Auth::Inherit | Auth::None => None,
        Auth::Basic { username, password } => Some(format!(
            "Basic (`{}` / `{}`)",
            escape_inline_code(username),
            escape_inline_code(password)
        )),
        Auth::Bearer { token } => Some(format!("Bearer (`{}`)", escape_inline_code(token))),
        Auth::ApiKey {
            location,
            key,
            value,
        } => {
            let loc = match location {
                ApiKeyLocation::Header => "Header",
                ApiKeyLocation::Query => "Query",
            };
            Some(format!(
                "API Key ({loc}: `{}` = `{}`)",
                escape_inline_code(key),
                escape_inline_code(value)
            ))
        }
    }
}

fn infer_code_fence_lang(content_type: &str) -> &'static str {
    let lower = content_type.to_ascii_lowercase();
    if lower.contains("json") {
        "json"
    } else if lower.contains("xml") {
        "xml"
    } else if lower.contains("html") {
        "html"
    } else if lower.contains("yaml") || lower.contains("yml") {
        "yaml"
    } else {
        "text"
    }
}

fn write_fenced_block(out: &mut String, lang: &str, content: &str) {
    let mut fence_len = 3usize;
    let mut run = 0usize;
    for ch in content.chars() {
        if ch == '`' {
            run += 1;
            if run >= fence_len {
                fence_len = run + 1;
            }
        } else {
            run = 0;
        }
    }
    let fence = "`".repeat(fence_len);
    out.push_str(&format!("{fence}{lang}\n{content}\n{fence}\n\n"));
}

fn escape_table_cell(text: &str) -> String {
    text.replace('|', "\\|")
        .replace('\r', "")
        .replace('\n', " ")
        .replace('`', "\\`")
}

fn escape_inline_code(text: &str) -> String {
    text.replace('`', "'").replace(['\r', '\n'], " ")
}

fn github_slug(heading: &str) -> String {
    let mut slug = String::new();
    for ch in heading.trim().chars() {
        if ch.is_alphanumeric() || ch == '_' || ch == '-' {
            for lower in ch.to_lowercase() {
                slug.push(lower);
            }
        } else if ch.is_whitespace() {
            slug.push('-');
        }
    }
    if slug.is_empty() {
        "section".to_string()
    } else {
        slug
    }
}
