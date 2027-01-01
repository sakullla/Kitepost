//! Core data model shared by the request pipeline, workspace store, importers
//! and both frontends (desktop UI and CLI).
//!
//! All collection-like sequences use `Vec` so serialization and deserialization
//! preserve user order and enabled/disabled state exactly.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::error::{KitepostError, Result};

fn default_true() -> bool {
    true
}

/// HTTP methods supported by the first release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum HttpMethod {
    Get,
    Post,
    Put,
    Patch,
    Delete,
    Head,
    Options,
}

impl HttpMethod {
    pub const ALL: [HttpMethod; 7] = [
        HttpMethod::Get,
        HttpMethod::Post,
        HttpMethod::Put,
        HttpMethod::Patch,
        HttpMethod::Delete,
        HttpMethod::Head,
        HttpMethod::Options,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
            Self::Head => "HEAD",
            Self::Options => "OPTIONS",
        }
    }
}

impl fmt::Display for HttpMethod {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for HttpMethod {
    type Err = KitepostError;

    fn from_str(s: &str) -> Result<Self> {
        match s.trim().to_ascii_uppercase().as_str() {
            "GET" => Ok(Self::Get),
            "POST" => Ok(Self::Post),
            "PUT" => Ok(Self::Put),
            "PATCH" => Ok(Self::Patch),
            "DELETE" => Ok(Self::Delete),
            "HEAD" => Ok(Self::Head),
            "OPTIONS" => Ok(Self::Options),
            other => Err(KitepostError::input(format!("不支持的 HTTP 方法: {other}"))),
        }
    }
}

/// Ordered key/value pair used for query parameters, headers and urlencoded
/// form fields. Disabled entries are kept in the saved model but never sent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Param {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub value: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub secret: bool,
}

impl Param {
    pub fn new(key: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            value: value.into(),
            enabled: true,
            secret: false,
        }
    }

    pub fn disabled(mut self) -> Self {
        self.enabled = false;
        self
    }

    pub fn secret(mut self) -> Self {
        self.secret = true;
        self
    }
}

/// Variable stored in a collection, folder or environment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Variable {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub value: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub secret: bool,
}

impl Variable {
    pub fn new(key: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            value: value.into(),
            enabled: true,
            secret: false,
        }
    }

    pub fn secret(mut self) -> Self {
        self.secret = true;
        self
    }

    pub fn disabled(mut self) -> Self {
        self.enabled = false;
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApiKeyLocation {
    #[default]
    Header,
    Query,
}

/// Authentication configuration. `Inherit` walks up to parent folders and the
/// collection; `None` explicitly stops inheritance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Auth {
    Inherit,
    None,
    Basic {
        #[serde(default)]
        username: String,
        #[serde(default)]
        password: String,
    },
    Bearer {
        #[serde(default)]
        token: String,
    },
    ApiKey {
        #[serde(default)]
        location: ApiKeyLocation,
        #[serde(default)]
        key: String,
        #[serde(default)]
        value: String,
    },
}

impl Default for Auth {
    fn default() -> Self {
        Self::Inherit
    }
}

impl ApiKeyLocation {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Header => "header",
            Self::Query => "query",
        }
    }
}

/// One part of a multipart/form-data body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FormPart {
    Field {
        #[serde(default)]
        key: String,
        #[serde(default)]
        value: String,
        #[serde(default = "default_true")]
        enabled: bool,
    },
    File {
        #[serde(default)]
        key: String,
        #[serde(default)]
        path: String,
        #[serde(default = "default_true")]
        enabled: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        content_type: Option<String>,
    },
}

impl FormPart {
    pub fn field(key: impl Into<String>, value: impl Into<String>) -> Self {
        Self::Field {
            key: key.into(),
            value: value.into(),
            enabled: true,
        }
    }

    pub fn file(key: impl Into<String>, path: impl Into<String>) -> Self {
        Self::File {
            key: key.into(),
            path: path.into(),
            enabled: true,
            content_type: None,
        }
    }

    pub fn key(&self) -> &str {
        match self {
            Self::Field { key, .. } | Self::File { key, .. } => key,
        }
    }

    pub fn is_enabled(&self) -> bool {
        match self {
            Self::Field { enabled, .. } | Self::File { enabled, .. } => *enabled,
        }
    }
}

/// Request body variants. The `Raw` `content_type` is used directly as the
/// Content-Type header when no explicit header is present.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RequestBody {
    None,
    Raw {
        #[serde(default)]
        content_type: String,
        #[serde(default)]
        text: String,
    },
    UrlEncoded {
        #[serde(default)]
        params: Vec<Param>,
    },
    Multipart {
        #[serde(default)]
        parts: Vec<FormPart>,
    },
    Binary {
        #[serde(default)]
        path: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        content_type: Option<String>,
    },
}

/// Default maximum number of HTTP redirects followed automatically.
pub const DEFAULT_MAX_REDIRECTS: u32 = 10;

/// Proxy routing mode for HTTP requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxyMode {
    /// Follow operating-system / environment proxy settings (default).
    #[default]
    System,
    /// Connect directly and bypass any system proxy.
    Direct,
    /// Route through an explicit HTTP, HTTPS or SOCKS5 proxy URL.
    Custom,
}

/// Proxy configuration shared by workspace defaults and per-request overrides.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ProxyConfig {
    #[serde(default)]
    pub mode: ProxyMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_proxy: Option<String>,
}

/// Optional per-request HTTP transport and Cookie overrides.
/// Any `None` field inherits the workspace/run default.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct HttpOptions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow_redirects: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_redirects: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify_tls: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy: Option<ProxyConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_send_cookies: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_store_cookies: Option<bool>,
}

impl HttpOptions {
    pub fn is_empty(&self) -> bool {
        self.follow_redirects.is_none()
            && self.max_redirects.is_none()
            && self.verify_tls.is_none()
            && self.proxy.is_none()
            && self.auto_send_cookies.is_none()
            && self.auto_store_cookies.is_none()
    }
}

/// Resolved HTTP transport and Cookie options after merging
/// per-request override > workspace/run default > built-in default.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectiveHttpOptions {
    pub follow_redirects: bool,
    pub max_redirects: u32,
    pub verify_tls: bool,
    pub proxy: ProxyConfig,
    pub auto_send_cookies: bool,
    pub auto_store_cookies: bool,
}

impl Default for EffectiveHttpOptions {
    fn default() -> Self {
        Self {
            follow_redirects: true,
            max_redirects: DEFAULT_MAX_REDIRECTS,
            verify_tls: true,
            proxy: ProxyConfig::default(),
            auto_send_cookies: true,
            auto_store_cookies: true,
        }
    }
}

impl EffectiveHttpOptions {
    /// Merge an optional per-request override on top of these defaults.
    pub fn with_override(&self, overrides: Option<&HttpOptions>) -> Self {
        let Some(overrides) = overrides else {
            return self.clone();
        };
        Self {
            follow_redirects: overrides.follow_redirects.unwrap_or(self.follow_redirects),
            max_redirects: overrides.max_redirects.unwrap_or(self.max_redirects),
            verify_tls: overrides.verify_tls.unwrap_or(self.verify_tls),
            proxy: overrides
                .proxy
                .clone()
                .unwrap_or_else(|| self.proxy.clone()),
            auto_send_cookies: overrides
                .auto_send_cookies
                .unwrap_or(self.auto_send_cookies),
            auto_store_cookies: overrides
                .auto_store_cookies
                .unwrap_or(self.auto_store_cookies),
        }
    }
}

/// Redacted summary of the actual HTTP request sent over the wire.
/// Kept in memory for UI inspection; never persisted into `history/`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SentRequestSummary {
    pub method: HttpMethod,
    /// Final resolved URL (after redirects when a response was received), redacted.
    pub url: String,
    #[serde(default)]
    pub headers: Vec<(String, String)>,
    #[serde(default)]
    pub tls_verification_skipped: bool,
    #[serde(default)]
    pub follow_redirects: bool,
}

/// Summary of a script execution stage (pre-request or post-response) recorded
/// inside [`RequestTimeline`]. Never carries variable values, only key names.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ScriptTimelineStage {
    #[serde(default)]
    pub executed_scripts: usize,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default)]
    pub error_count: usize,
    #[serde(default)]
    pub changed_variable_keys: Vec<String>,
    #[serde(default)]
    pub assertions_passed: usize,
    #[serde(default)]
    pub assertions_failed: usize,
}

/// Redacted record of one HTTP hop (initial request or redirect hop) inside
/// [`RequestTimeline`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpHopRecord {
    /// 1-based hop sequence number.
    pub index: usize,
    pub method: HttpMethod,
    pub url: String,
    #[serde(default)]
    pub tls_verification_skipped: bool,
    #[serde(default)]
    pub proxy_mode: ProxyMode,
    #[serde(default)]
    pub request_headers: Vec<(String, String)>,
    #[serde(default)]
    pub attached_cookie_names: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub redirect_location: Option<String>,
    #[serde(default)]
    pub response_headers: Vec<(String, String)>,
    #[serde(default)]
    pub set_cookie_names: Vec<String>,
    #[serde(default)]
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// In-memory end-to-end execution timeline for one request. Kept in memory for
/// UI inspection; never persisted into `history/` or CI JSON reports.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct RequestTimeline {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pre_script: Option<ScriptTimelineStage>,
    #[serde(default)]
    pub hops: Vec<HttpHopRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub post_script: Option<ScriptTimelineStage>,
    #[serde(default)]
    pub total_duration_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_stage: Option<String>,
}

impl Default for RequestBody {
    fn default() -> Self {
        Self::None
    }
}

/// Script execution phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScriptStage {
    PreRequest,
    PostResponse,
}

impl ScriptStage {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PreRequest => "pre-request",
            Self::PostResponse => "post-response",
        }
    }
}

/// A single script event. Multiple events for the same stage are executed in
/// their stored order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScriptEvent {
    pub stage: ScriptStage,
    #[serde(default)]
    pub code: String,
}

impl ScriptEvent {
    pub fn pre_request(code: impl Into<String>) -> Self {
        Self {
            stage: ScriptStage::PreRequest,
            code: code.into(),
        }
    }

    pub fn post_response(code: impl Into<String>) -> Self {
        Self {
            stage: ScriptStage::PostResponse,
            code: code.into(),
        }
    }
}

/// Ordered scripts attached to a collection, folder or request.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Scripts {
    #[serde(default)]
    pub events: Vec<ScriptEvent>,
}

impl Scripts {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    pub fn push_pre_request(&mut self, code: impl Into<String>) {
        self.events.push(ScriptEvent::pre_request(code));
    }

    pub fn push_post_response(&mut self, code: impl Into<String>) {
        self.events.push(ScriptEvent::post_response(code));
    }

    /// Replace all pre-request events with a single script. An empty script
    /// removes the existing pre-request events.
    pub fn set_pre_request(&mut self, code: impl Into<String>) {
        self.events
            .retain(|event| event.stage != ScriptStage::PreRequest);
        let code = code.into();
        if !code.is_empty() {
            self.events.push(ScriptEvent::pre_request(code));
        }
    }

    /// Replace all post-response events with a single script. An empty script
    /// removes the existing post-response events.
    pub fn set_post_response(&mut self, code: impl Into<String>) {
        self.events
            .retain(|event| event.stage != ScriptStage::PostResponse);
        let code = code.into();
        if !code.is_empty() {
            self.events.push(ScriptEvent::post_response(code));
        }
    }

    pub fn scripts_for(&self, stage: ScriptStage) -> impl Iterator<Item = &str> {
        self.events
            .iter()
            .filter(move |event| event.stage == stage)
            .map(|event| event.code.as_str())
    }

    pub fn has_stage(&self, stage: ScriptStage) -> bool {
        self.scripts_for(stage).any(|code| !code.trim().is_empty())
    }
}

/// Editable request definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub id: Uuid,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub method: HttpMethod,
    pub url: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub path_params: Vec<Param>,
    #[serde(default)]
    pub query: Vec<Param>,
    #[serde(default)]
    pub headers: Vec<Param>,
    #[serde(default)]
    pub body: RequestBody,
    #[serde(default)]
    pub auth: Auth,
    #[serde(default)]
    pub scripts: Scripts,
    /// Per-request timeout in milliseconds. `None` uses the environment/default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<u64>,
    /// Optional per-request HTTP transport and Cookie overrides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub http_options: Option<HttpOptions>,
}

impl Request {
    pub fn new(name: impl Into<String>, method: HttpMethod, url: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            description: None,
            method,
            url: url.into(),
            path_params: Vec::new(),
            query: Vec::new(),
            headers: Vec::new(),
            body: RequestBody::None,
            auth: Auth::Inherit,
            scripts: Scripts::new(),
            timeout_ms: None,
            http_options: None,
        }
    }
}

/// Folder node in a collection tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Folder {
    pub id: Uuid,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub variables: Vec<Variable>,
    #[serde(default)]
    pub auth: Auth,
    #[serde(default)]
    pub scripts: Scripts,
    #[serde(default)]
    pub items: Vec<Item>,
}

impl Folder {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            description: None,
            variables: Vec::new(),
            auth: Auth::Inherit,
            scripts: Scripts::new(),
            items: Vec::new(),
        }
    }
}

/// Collection tree node: either a folder or a request, order preserved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Item {
    Folder(Folder),
    Request(Request),
}

impl Item {
    pub fn id(&self) -> Uuid {
        match self {
            Self::Folder(folder) => folder.id,
            Self::Request(request) => request.id,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Folder(folder) => &folder.name,
            Self::Request(request) => &request.name,
        }
    }

    pub fn as_folder(&self) -> Option<&Folder> {
        match self {
            Self::Folder(folder) => Some(folder),
            Self::Request(_) => None,
        }
    }

    pub fn as_request(&self) -> Option<&Request> {
        match self {
            Self::Folder(_) => None,
            Self::Request(request) => Some(request),
        }
    }

    pub fn as_folder_mut(&mut self) -> Option<&mut Folder> {
        match self {
            Self::Folder(folder) => Some(folder),
            Self::Request(_) => None,
        }
    }

    pub fn as_request_mut(&mut self) -> Option<&mut Request> {
        match self {
            Self::Folder(_) => None,
            Self::Request(request) => Some(request),
        }
    }
}

/// A collection with ordered folders/requests and inherited settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Collection {
    pub id: Uuid,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub variables: Vec<Variable>,
    #[serde(default)]
    pub auth: Auth,
    #[serde(default)]
    pub scripts: Scripts,
    #[serde(default)]
    pub items: Vec<Item>,
}

impl Collection {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            description: None,
            variables: Vec::new(),
            auth: Auth::Inherit,
            scripts: Scripts::new(),
            items: Vec::new(),
        }
    }

    /// Depth-first flattening of requests using the same order the runner uses.
    pub fn flatten_requests(&self) -> Vec<FlatRequest<'_>> {
        let mut out = Vec::new();
        let mut path = vec![self.name.clone()];
        let mut folders = Vec::new();
        flatten_items(&self.items, &mut path, &mut folders, &mut out);
        out
    }

    pub fn find_request(&self, id: Uuid) -> Option<&Request> {
        find_request_in(&self.items, id)
    }

    pub fn find_folder(&self, id: Uuid) -> Option<&Folder> {
        find_folder_in(&self.items, id)
    }
}

fn find_request_in(items: &[Item], id: Uuid) -> Option<&Request> {
    for item in items {
        match item {
            Item::Request(request) if request.id == id => return Some(request),
            Item::Folder(folder) => {
                if let Some(found) = find_request_in(&folder.items, id) {
                    return Some(found);
                }
            }
            Item::Request(_) => {}
        }
    }
    None
}

fn find_folder_in(items: &[Item], id: Uuid) -> Option<&Folder> {
    for item in items {
        if let Item::Folder(folder) = item {
            if folder.id == id {
                return Some(folder);
            }
            if let Some(found) = find_folder_in(&folder.items, id) {
                return Some(found);
            }
        }
    }
    None
}

/// Flattened request together with its display path and folder ancestry.
#[derive(Debug, Clone)]
pub struct FlatRequest<'a> {
    /// Display path `Collection / Folder / Request`, with `#n` appended only
    /// when sibling names collide.
    pub path: String,
    pub request: &'a Request,
    /// Folder chain from outermost to innermost (excluding the collection).
    pub folders: Vec<&'a Folder>,
}

fn child_labels(items: &[Item]) -> Vec<String> {
    let mut totals = std::collections::HashMap::<String, usize>::new();
    for item in items {
        *totals.entry(item.name().to_string()).or_insert(0) += 1;
    }
    let mut seen = std::collections::HashMap::<String, usize>::new();
    items
        .iter()
        .map(|item| {
            let name = item.name().to_string();
            let total = totals.get(&name).copied().unwrap_or(1);
            if total > 1 {
                let index = seen.entry(name.clone()).or_insert(0);
                *index += 1;
                format!("{name} #{index}")
            } else {
                name
            }
        })
        .collect()
}

fn flatten_items<'a>(
    items: &'a [Item],
    path: &mut Vec<String>,
    folders: &mut Vec<&'a Folder>,
    out: &mut Vec<FlatRequest<'a>>,
) {
    let labels = child_labels(items);
    for (item, label) in items.iter().zip(labels) {
        path.push(label);
        match item {
            Item::Request(request) => {
                out.push(FlatRequest {
                    path: path.join(" / "),
                    request,
                    folders: folders.clone(),
                });
            }
            Item::Folder(folder) => {
                folders.push(folder);
                flatten_items(&folder.items, path, folders, out);
                folders.pop();
            }
        }
        path.pop();
    }
}

/// Environment with ordered variables.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Environment {
    pub id: Uuid,
    pub name: String,
    #[serde(default)]
    pub variables: Vec<Variable>,
}

impl Environment {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            variables: Vec::new(),
        }
    }
}

/// History entry stores metadata and a sanitized request snapshot only.
/// Response bodies are deliberately not part of the model and therefore can
/// never be persisted into `history/`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: Uuid,
    /// Milliseconds since Unix epoch; also part of the history filename.
    pub sent_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment_id: Option<Uuid>,
    #[serde(default)]
    pub request_path: String,
    pub request: Request,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_code: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
}

impl HistoryEntry {
    pub fn new(sent_at_ms: u64, request_path: impl Into<String>, request: Request) -> Self {
        Self {
            id: Uuid::new_v4(),
            sent_at_ms,
            collection_id: None,
            environment_id: None,
            request_path: request_path.into(),
            request,
            status_code: None,
            duration_ms: None,
        }
    }
}

/// Persistent workspace settings stored in `settings.json`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_environment_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_timeout_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow_redirects: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_redirects: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify_tls: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proxy: Option<ProxyConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_send_cookies: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_store_cookies: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persist_cookies: Option<bool>,
}

impl Settings {
    /// Resolve workspace-level HTTP transport and Cookie defaults.
    pub fn effective_http_options(&self) -> EffectiveHttpOptions {
        let defaults = EffectiveHttpOptions::default();
        EffectiveHttpOptions {
            follow_redirects: self.follow_redirects.unwrap_or(defaults.follow_redirects),
            max_redirects: self.max_redirects.unwrap_or(defaults.max_redirects),
            verify_tls: self.verify_tls.unwrap_or(defaults.verify_tls),
            proxy: self.proxy.clone().unwrap_or(defaults.proxy),
            auto_send_cookies: self.auto_send_cookies.unwrap_or(defaults.auto_send_cookies),
            auto_store_cookies: self
                .auto_store_cookies
                .unwrap_or(defaults.auto_store_cookies),
        }
    }
}

/// Warning emitted when a workspace JSON file contains fields Kitepost does
/// not understand. The known fields are still loaded; callers can show the
/// warning without losing data.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnknownFieldWarning {
    /// File path or logical source name.
    pub source: String,
    /// Serde path of the ignored field, e.g. `items[0].request.unknown`.
    pub path: String,
}

impl fmt::Display for UnknownFieldWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: 未知字段 {}", self.source, self.path)
    }
}

/// Deserialize JSON while collecting ignored/unknown field paths via
/// `serde_ignored`. Useful for workspace files, imports and round-trip checks.
pub fn deserialize_with_warnings<T: serde::de::DeserializeOwned>(
    text: &str,
    source: impl Into<String>,
) -> Result<(T, Vec<UnknownFieldWarning>)> {
    let source = source.into();
    let mut warnings = Vec::new();
    let mut deserializer = serde_json::Deserializer::from_str(text);
    let value = serde_ignored::deserialize(&mut deserializer, |path| {
        warnings.push(UnknownFieldWarning {
            source: source.clone(),
            path: path.to_string(),
        });
    })?;
    deserializer.end()?;
    Ok((value, warnings))
}

/// Redact an arbitrary JSON value through the shared redactor.
pub fn redact_json_value(value: &Value, redactor: &crate::redact::Redactor) -> Value {
    redactor.redact_json(value)
}

const COLLECTION_FIELDS: &[&str] = &[
    "id",
    "name",
    "description",
    "variables",
    "auth",
    "scripts",
    "items",
];
const FOLDER_FIELDS: &[&str] = &[
    "id",
    "name",
    "description",
    "variables",
    "auth",
    "scripts",
    "items",
];
const REQUEST_FIELDS: &[&str] = &[
    "id",
    "name",
    "description",
    "method",
    "url",
    "path_params",
    "query",
    "headers",
    "body",
    "auth",
    "scripts",
    "timeout_ms",
    "http_options",
];
const PARAM_FIELDS: &[&str] = &["key", "value", "enabled", "secret"];
const VARIABLE_FIELDS: &[&str] = &["key", "value", "enabled", "secret"];
const ENVIRONMENT_FIELDS: &[&str] = &["id", "name", "variables"];
const HISTORY_FIELDS: &[&str] = &[
    "id",
    "sent_at_ms",
    "collection_id",
    "environment_id",
    "request_path",
    "request",
    "status_code",
    "duration_ms",
];
const SETTINGS_FIELDS: &[&str] = &[
    "active_environment_id",
    "default_timeout_ms",
    "follow_redirects",
    "max_redirects",
    "verify_tls",
    "proxy",
    "auto_send_cookies",
    "auto_store_cookies",
    "persist_cookies",
];
const HTTP_OPTIONS_FIELDS: &[&str] = &[
    "follow_redirects",
    "max_redirects",
    "verify_tls",
    "proxy",
    "auto_send_cookies",
    "auto_store_cookies",
];
const PROXY_CONFIG_FIELDS: &[&str] = &["mode", "url", "username", "password", "no_proxy"];
const SCRIPT_EVENT_FIELDS: &[&str] = &["stage", "code"];

fn joined_path(base: &str, key: &str) -> String {
    if base.is_empty() {
        key.to_string()
    } else {
        format!("{base}.{key}")
    }
}

fn array_path(base: &str, index: usize) -> String {
    if base.is_empty() {
        format!("[{index}]")
    } else {
        format!("{base}[{index}]")
    }
}

fn scan_known(
    object: &serde_json::Map<String, Value>,
    known: &[&str],
    base: &str,
    source: &str,
    out: &mut Vec<UnknownFieldWarning>,
) {
    for key in object.keys() {
        if !known.iter().any(|allowed| allowed == key) {
            out.push(UnknownFieldWarning {
                source: source.to_string(),
                path: joined_path(base, key),
            });
        }
    }
}

fn scan_params(
    value: Option<&Value>,
    base: &str,
    source: &str,
    out: &mut Vec<UnknownFieldWarning>,
) {
    if let Some(Value::Array(items)) = value {
        for (index, item) in items.iter().enumerate() {
            if let Some(object) = item.as_object() {
                scan_known(object, PARAM_FIELDS, &array_path(base, index), source, out);
            }
        }
    }
}

fn scan_variables(
    value: Option<&Value>,
    base: &str,
    source: &str,
    out: &mut Vec<UnknownFieldWarning>,
) {
    if let Some(Value::Array(items)) = value {
        for (index, item) in items.iter().enumerate() {
            if let Some(object) = item.as_object() {
                scan_known(
                    object,
                    VARIABLE_FIELDS,
                    &array_path(base, index),
                    source,
                    out,
                );
            }
        }
    }
}

fn scan_scripts(
    value: Option<&Value>,
    base: &str,
    source: &str,
    out: &mut Vec<UnknownFieldWarning>,
) {
    let Some(Value::Object(object)) = value else {
        return;
    };
    scan_known(object, &["events"], base, source, out);
    if let Some(Value::Array(events)) = object.get("events") {
        for (index, event) in events.iter().enumerate() {
            if let Some(event_obj) = event.as_object() {
                scan_known(
                    event_obj,
                    SCRIPT_EVENT_FIELDS,
                    &array_path(&joined_path(base, "events"), index),
                    source,
                    out,
                );
            }
        }
    }
}

fn scan_auth(value: Option<&Value>, base: &str, source: &str, out: &mut Vec<UnknownFieldWarning>) {
    let Some(Value::Object(object)) = value else {
        return;
    };
    let auth_type = object.get("type").and_then(Value::as_str).unwrap_or("");
    let known: &[&str] = match auth_type {
        "inherit" | "none" => &["type"],
        "basic" => &["type", "username", "password"],
        "bearer" => &["type", "token"],
        "api_key" => &["type", "location", "key", "value"],
        _ => &["type"],
    };
    scan_known(object, known, base, source, out);
}

fn scan_body(value: Option<&Value>, base: &str, source: &str, out: &mut Vec<UnknownFieldWarning>) {
    let Some(Value::Object(object)) = value else {
        return;
    };
    let body_type = object.get("type").and_then(Value::as_str).unwrap_or("");
    let known: &[&str] = match body_type {
        "none" => &["type"],
        "raw" => &["type", "content_type", "text"],
        "url_encoded" => &["type", "params"],
        "multipart" => &["type", "parts"],
        "binary" => &["type", "path", "content_type"],
        _ => &["type"],
    };
    scan_known(object, known, base, source, out);
    if body_type == "url_encoded" {
        scan_params(
            object.get("params"),
            &joined_path(base, "params"),
            source,
            out,
        );
    }
    if body_type == "multipart" {
        if let Some(Value::Array(parts)) = object.get("parts") {
            for (index, part) in parts.iter().enumerate() {
                if let Some(part_obj) = part.as_object() {
                    let part_type = part_obj.get("type").and_then(Value::as_str).unwrap_or("");
                    let known: &[&str] = if part_type == "file" {
                        &["type", "key", "path", "enabled", "content_type"]
                    } else {
                        &["type", "key", "value", "enabled"]
                    };
                    scan_known(
                        part_obj,
                        known,
                        &array_path(&joined_path(base, "parts"), index),
                        source,
                        out,
                    );
                }
            }
        }
    }
}

fn scan_proxy(value: Option<&Value>, base: &str, source: &str, out: &mut Vec<UnknownFieldWarning>) {
    if let Some(Value::Object(object)) = value {
        scan_known(object, PROXY_CONFIG_FIELDS, base, source, out);
    }
}

fn scan_http_options(
    value: Option<&Value>,
    base: &str,
    source: &str,
    out: &mut Vec<UnknownFieldWarning>,
) {
    let Some(Value::Object(object)) = value else {
        return;
    };
    scan_known(object, HTTP_OPTIONS_FIELDS, base, source, out);
    scan_proxy(
        object.get("proxy"),
        &joined_path(base, "proxy"),
        source,
        out,
    );
}

fn scan_request_object(
    object: &serde_json::Map<String, Value>,
    base: &str,
    allow_type: bool,
    source: &str,
    out: &mut Vec<UnknownFieldWarning>,
) {
    let mut known: Vec<&str> = REQUEST_FIELDS.to_vec();
    if allow_type {
        known.push("type");
    }
    scan_known(object, &known, base, source, out);
    scan_params(
        object.get("path_params"),
        &joined_path(base, "path_params"),
        source,
        out,
    );
    scan_params(
        object.get("query"),
        &joined_path(base, "query"),
        source,
        out,
    );
    scan_params(
        object.get("headers"),
        &joined_path(base, "headers"),
        source,
        out,
    );
    scan_body(object.get("body"), &joined_path(base, "body"), source, out);
    scan_auth(object.get("auth"), &joined_path(base, "auth"), source, out);
    scan_scripts(
        object.get("scripts"),
        &joined_path(base, "scripts"),
        source,
        out,
    );
    scan_http_options(
        object.get("http_options"),
        &joined_path(base, "http_options"),
        source,
        out,
    );
}

fn scan_items(value: Option<&Value>, base: &str, source: &str, out: &mut Vec<UnknownFieldWarning>) {
    let Some(Value::Array(items)) = value else {
        return;
    };
    for (index, item) in items.iter().enumerate() {
        let Some(object) = item.as_object() else {
            continue;
        };
        let item_path = array_path(base, index);
        match object.get("type").and_then(Value::as_str) {
            Some("request") => {
                scan_request_object(object, &item_path, true, source, out);
            }
            Some("folder") => {
                let mut known: Vec<&str> = FOLDER_FIELDS.to_vec();
                known.push("type");
                scan_known(object, &known, &item_path, source, out);
                scan_variables(
                    object.get("variables"),
                    &joined_path(&item_path, "variables"),
                    source,
                    out,
                );
                scan_auth(
                    object.get("auth"),
                    &joined_path(&item_path, "auth"),
                    source,
                    out,
                );
                scan_scripts(
                    object.get("scripts"),
                    &joined_path(&item_path, "scripts"),
                    source,
                    out,
                );
                scan_items(
                    object.get("items"),
                    &joined_path(&item_path, "items"),
                    source,
                    out,
                );
            }
            _ => {}
        }
    }
}

/// Schema-aware unknown-field scan for a serialized collection. `serde_ignored`
/// cannot see unknown fields nested inside internally-tagged `Item`/`Body`
/// values, so workspace loading combines both sources.
pub fn scan_collection_unknown_fields(
    value: &Value,
    source: impl Into<String>,
) -> Vec<UnknownFieldWarning> {
    let source = source.into();
    let mut out = Vec::new();
    if let Some(object) = value.as_object() {
        scan_known(object, COLLECTION_FIELDS, "", &source, &mut out);
        scan_variables(object.get("variables"), "variables", &source, &mut out);
        scan_auth(object.get("auth"), "auth", &source, &mut out);
        scan_scripts(object.get("scripts"), "scripts", &source, &mut out);
        scan_items(object.get("items"), "items", &source, &mut out);
    }
    out
}

/// Schema-aware unknown-field scan for a serialized environment.
pub fn scan_environment_unknown_fields(
    value: &Value,
    source: impl Into<String>,
) -> Vec<UnknownFieldWarning> {
    let source = source.into();
    let mut out = Vec::new();
    if let Some(object) = value.as_object() {
        scan_known(object, ENVIRONMENT_FIELDS, "", &source, &mut out);
        scan_variables(object.get("variables"), "variables", &source, &mut out);
    }
    out
}

/// Schema-aware unknown-field scan for a serialized history entry.
pub fn scan_history_unknown_fields(
    value: &Value,
    source: impl Into<String>,
) -> Vec<UnknownFieldWarning> {
    let source = source.into();
    let mut out = Vec::new();
    if let Some(object) = value.as_object() {
        scan_known(object, HISTORY_FIELDS, "", &source, &mut out);
        if let Some(Value::Object(request)) = object.get("request") {
            scan_request_object(request, "request", false, &source, &mut out);
        }
    }
    out
}

/// Schema-aware unknown-field scan for `settings.json`.
pub fn scan_settings_unknown_fields(
    value: &Value,
    source: impl Into<String>,
) -> Vec<UnknownFieldWarning> {
    let source = source.into();
    let mut out = Vec::new();
    if let Some(object) = value.as_object() {
        scan_known(object, SETTINGS_FIELDS, "", &source, &mut out);
        scan_proxy(object.get("proxy"), "proxy", &source, &mut out);
    }
    out
}
