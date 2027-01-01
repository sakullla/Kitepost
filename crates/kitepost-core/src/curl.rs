//! Hand-written cURL parser and POSIX-safe cURL exporter.
//!
//! The parser only tokenises the pasted text: it never invokes a system
//! shell, never reads `@file` payloads and never executes command
//! substitutions. Any option or shell construct that cannot be represented
//! equivalently in the [`Request`] model is reported as a [`CurlWarning`] and
//! sets [`CurlImport::blocked`] so callers keep the request from being sent
//! until the user resolves the warning.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::error::{KitepostError, Result};
use crate::model::{Auth, FormPart, HttpMethod, Param, Request, RequestBody};
use crate::redact::{redact_cookie_header_value, redact_request_snapshot, Redactor};

/// One cURL option/construct that could not be converted equivalently.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurlWarning {
    /// cURL option or shell token that triggered the warning, e.g. `--location`.
    pub option: String,
    /// Explanation of why it cannot be represented.
    pub reason: String,
}

impl CurlWarning {
    pub fn new(option: impl Into<String>, reason: impl Into<String>) -> Self {
        Self {
            option: option.into(),
            reason: reason.into(),
        }
    }
}

impl fmt::Display for CurlWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.option, self.reason)
    }
}

/// Result of parsing one cURL command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurlImport {
    pub request: Request,
    pub warnings: Vec<CurlWarning>,
    /// True when any unconvertible option/construct was encountered. The
    /// request must not be sent until the user resolves the warnings.
    pub blocked: bool,
}

impl CurlImport {
    pub fn is_blocked(&self) -> bool {
        self.blocked || !self.warnings.is_empty()
    }
}

/// Options controlling cURL export.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CurlExportOptions {
    /// Replace secret-flagged/literal credential values with placeholders.
    /// `{{variable}}` references are always preserved. Defaults to `true`.
    pub redact_secrets: bool,
}

impl Default for CurlExportOptions {
    fn default() -> Self {
        Self {
            redact_secrets: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum DataPiece {
    Raw(String),
    UrlEncoded {
        name: Option<String>,
        content: String,
    },
}

// ---------------------------------------------------------------------------
// Lexer
// ---------------------------------------------------------------------------

fn shell_expansion_start(next: char) -> bool {
    matches!(
        next,
        '(' | '{' | '?' | '@' | '*' | '#' | '$' | '!' | '-' | '_'
    ) || next.is_ascii_alphanumeric()
}

fn lex(input: &str, warnings: &mut Vec<CurlWarning>) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut chars = input.chars().peekable();

    fn flush(tokens: &mut Vec<String>, current: &mut String, in_token: &mut bool) {
        if *in_token {
            tokens.push(std::mem::take(current));
            *in_token = false;
        }
    }

    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                flush(&mut tokens, &mut current, &mut in_token);
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
            }
            '\n' | ' ' | '\t' => {
                flush(&mut tokens, &mut current, &mut in_token);
            }
            '\\' => match chars.peek().copied() {
                Some('\n') => {
                    chars.next();
                }
                Some('\r') => {
                    chars.next();
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                }
                Some(next) => {
                    chars.next();
                    current.push(next);
                    in_token = true;
                }
                None => {
                    current.push('\\');
                    in_token = true;
                }
            },
            '\'' => {
                in_token = true;
                let mut closed = false;
                while let Some(c) = chars.next() {
                    if c == '\'' {
                        closed = true;
                        break;
                    }
                    current.push(c);
                }
                if !closed {
                    warnings.push(CurlWarning::new("'", "单引号未闭合"));
                }
            }
            '"' => {
                in_token = true;
                let mut closed = false;
                while let Some(c) = chars.next() {
                    if c == '"' {
                        closed = true;
                        break;
                    }
                    match c {
                        '\\' => match chars.peek().copied() {
                            Some('"') => {
                                chars.next();
                                current.push('"');
                            }
                            Some('\\') => {
                                chars.next();
                                current.push('\\');
                            }
                            Some('$') => {
                                chars.next();
                                current.push('$');
                            }
                            Some('`') => {
                                chars.next();
                                current.push('`');
                            }
                            Some('\n') => {
                                chars.next();
                            }
                            Some('\r') => {
                                chars.next();
                                if chars.peek() == Some(&'\n') {
                                    chars.next();
                                }
                            }
                            Some(other) => {
                                chars.next();
                                current.push('\\');
                                current.push(other);
                            }
                            None => current.push('\\'),
                        },
                        '$' => {
                            if let Some(next) = chars.peek().copied() {
                                if shell_expansion_start(next) {
                                    warnings.push(CurlWarning::new(
                                        "$",
                                        "双引号内包含 Shell 变量/命令展开，无法静态解析",
                                    ));
                                }
                            }
                            current.push(c);
                        }
                        '`' => {
                            warnings.push(CurlWarning::new(
                                "`",
                                "包含 Shell 命令替换（反引号），无法静态解析",
                            ));
                            current.push(c);
                        }
                        other => current.push(other),
                    }
                }
                if !closed {
                    warnings.push(CurlWarning::new("\"", "双引号未闭合"));
                }
            }
            '$' => {
                if let Some(next) = chars.peek().copied() {
                    if shell_expansion_start(next) {
                        warnings.push(CurlWarning::new(
                            "$",
                            "包含 Shell 变量/命令展开，无法静态解析",
                        ));
                    }
                }
                current.push(ch);
                in_token = true;
            }
            '`' => {
                // PowerShell line continuation: trailing backtick before newline.
                match chars.peek().copied() {
                    Some('\n') => {
                        chars.next();
                    }
                    Some('\r') => {
                        chars.next();
                        if chars.peek() == Some(&'\n') {
                            chars.next();
                        }
                    }
                    _ => {
                        warnings.push(CurlWarning::new(
                            "`",
                            "包含 Shell 命令替换（反引号），无法静态解析",
                        ));
                        current.push(ch);
                        in_token = true;
                    }
                }
            }
            '^' => {
                // Windows cmd line continuation: trailing caret before newline.
                match chars.peek().copied() {
                    Some('\n') => {
                        chars.next();
                    }
                    Some('\r') => {
                        chars.next();
                        if chars.peek() == Some(&'\n') {
                            chars.next();
                        }
                    }
                    _ => {
                        current.push(ch);
                        in_token = true;
                    }
                }
            }
            '|' | ';' => {
                flush(&mut tokens, &mut current, &mut in_token);
                let reason = if ch == '|' {
                    "包含管道操作符 |，无法等价表示"
                } else {
                    "包含命令分隔符 ;，无法等价表示"
                };
                warnings.push(CurlWarning::new(ch.to_string(), reason));
            }
            '>' | '<' => {
                flush(&mut tokens, &mut current, &mut in_token);
                warnings.push(CurlWarning::new(
                    ch.to_string(),
                    "包含 Shell 重定向，无法等价表示",
                ));
            }
            '&' => {
                if chars.peek() == Some(&'&') {
                    chars.next();
                    flush(&mut tokens, &mut current, &mut in_token);
                    warnings.push(CurlWarning::new(
                        "&&",
                        "包含 Shell 命令连接符 &&，无法等价表示",
                    ));
                } else {
                    // Keep a single `&` inside the current token: unquoted URLs
                    // with query strings are common in pasted cURL commands.
                    current.push('&');
                    in_token = true;
                }
            }
            other => {
                current.push(other);
                in_token = true;
            }
        }
    }
    flush(&mut tokens, &mut current, &mut in_token);
    tokens
}

// ---------------------------------------------------------------------------
// Option tables
// ---------------------------------------------------------------------------

fn short_takes_arg(c: char) -> bool {
    matches!(
        c,
        'X' | 'H'
            | 'd'
            | 'F'
            | 'u'
            | 'A'
            | 'e'
            | 'b'
            | 'c'
            | 'D'
            | 'E'
            | 'K'
            | 'm'
            | 'o'
            | 'T'
            | 'U'
            | 'w'
            | 'x'
            | 'y'
            | 'z'
            | 'C'
            | 'r'
            | 'P'
            | 'Q'
            | 't'
    )
}

fn long_takes_arg(name: &str) -> bool {
    matches!(
        name,
        "--url"
            | "--request"
            | "--header"
            | "--data"
            | "--data-ascii"
            | "--data-raw"
            | "--data-binary"
            | "--data-urlencode"
            | "--form"
            | "--form-string"
            | "--user"
            | "--user-agent"
            | "--referer"
            | "--cookie"
            | "--cookie-jar"
            | "--output"
            | "--write-out"
            | "--upload-file"
            | "--proxy"
            | "--proxy-user"
            | "--cert"
            | "--key"
            | "--cacert"
            | "--capath"
            | "--connect-timeout"
            | "--max-time"
            | "--retry"
            | "--retry-delay"
            | "--retry-max-time"
            | "--dump-header"
            | "--config"
            | "--resolve"
            | "--connect-to"
            | "--interface"
            | "--limit-rate"
            | "--max-redirs"
            | "--json"
            | "--oauth2-bearer"
            | "--request-target"
            | "--unix-socket"
            | "--http-version"
            | "--ciphers"
            | "--cert-type"
            | "--key-type"
            | "--pass"
            | "--proto"
            | "--proto-redir"
            | "--tls-max"
            | "--expect100-timeout"
            | "--keepalive-time"
            | "--local-port"
            | "--dns-servers"
            | "--range"
            | "--continue-at"
    )
}

// ---------------------------------------------------------------------------
// Parser state and option handlers
// ---------------------------------------------------------------------------

struct Parser {
    method_override: Option<HttpMethod>,
    head: bool,
    get: bool,
    saw_data: bool,
    saw_form: bool,
    urls: Vec<String>,
    headers: Vec<Param>,
    data: Vec<DataPiece>,
    forms: Vec<FormPart>,
    auth: Auth,
    warnings: Vec<CurlWarning>,
}

impl Parser {
    fn new() -> Self {
        Self {
            method_override: None,
            head: false,
            get: false,
            saw_data: false,
            saw_form: false,
            urls: Vec::new(),
            headers: Vec::new(),
            data: Vec::new(),
            forms: Vec::new(),
            auth: Auth::Inherit,
            warnings: Vec::new(),
        }
    }

    fn warn(&mut self, option: impl Into<String>, reason: impl Into<String>) {
        self.warnings.push(CurlWarning::new(option, reason));
    }

    fn set_method(&mut self, raw: &str) {
        let trimmed = raw.trim();
        match trimmed.parse::<HttpMethod>() {
            Ok(method) => self.method_override = Some(method),
            Err(_) => {
                let reason = if trimmed.is_empty() {
                    "请求方法为空，无法转换".to_string()
                } else {
                    format!("不支持的 HTTP 方法 {trimmed}，无法等价转换")
                };
                self.warn("-X/--request", reason);
            }
        }
    }

    fn add_header_raw(&mut self, raw: &str) {
        if raw.is_empty() {
            self.warn("-H/--header", "请求头为空，已忽略");
            return;
        }
        if raw.starts_with('@') {
            self.warn("-H/--header", "从文件读取请求头（@file）无法静态转换");
            return;
        }
        match raw.split_once(':') {
            Some((name, value)) => {
                let name = name.trim();
                if name.is_empty() {
                    self.warn("-H/--header", format!("请求头缺少名称: {raw}"));
                    return;
                }
                self.headers
                    .push(Param::new(name, value.trim_start().to_string()));
            }
            None => {
                if raw.ends_with(';') {
                    self.warn("-H/--header", format!("无法等价表示的空请求头语法: {raw}"));
                } else {
                    self.warn(
                        "-H/--header",
                        format!("无法解析的请求头（缺少冒号）: {raw}"),
                    );
                }
            }
        }
    }

    fn add_data(&mut self, raw: String, allow_at: bool, option: &str) {
        if allow_at && raw.starts_with('@') {
            self.warn(
                option,
                format!("从文件读取请求数据（{raw}）无法静态转换，已跳过该数据"),
            );
            return;
        }
        self.data.push(DataPiece::Raw(raw));
    }

    fn add_data_urlencode(&mut self, raw: &str) {
        if raw.starts_with('@') {
            self.warn(
                "--data-urlencode",
                "从文件读取请求数据（@file）无法静态转换，已跳过该数据",
            );
            return;
        }
        if let Some((name, content)) = raw.split_once('=') {
            self.data.push(DataPiece::UrlEncoded {
                name: Some(name.to_string()),
                content: content.to_string(),
            });
        } else if raw.contains('@') {
            self.warn(
                "--data-urlencode",
                "从文件读取请求数据（name@file）无法静态转换，已跳过该数据",
            );
        } else {
            self.data.push(DataPiece::UrlEncoded {
                name: None,
                content: raw.to_string(),
            });
        }
    }

    fn add_user(&mut self, raw: &str) {
        match raw.split_once(':') {
            Some((username, password)) => {
                self.auth = Auth::Basic {
                    username: username.to_string(),
                    password: password.to_string(),
                };
            }
            None => {
                self.warn(
                    "-u/--user",
                    "未提供密码（curl 会交互式询问密码），无法等价转换",
                );
                self.auth = Auth::Basic {
                    username: raw.to_string(),
                    password: String::new(),
                };
            }
        }
    }

    fn add_form(&mut self, raw: &str, force_string: bool) {
        let option = if force_string {
            "--form-string"
        } else {
            "-F/--form"
        };
        let Some((key, rest)) = raw.split_once('=') else {
            self.warn(option, format!("表单字段缺少 '='，无法解析: {raw}"));
            return;
        };
        if key.is_empty() {
            self.warn(option, "表单字段名为空，已跳过");
            return;
        }
        if force_string {
            self.forms.push(FormPart::Field {
                key: key.to_string(),
                value: rest.to_string(),
                enabled: true,
            });
            return;
        }
        if rest.starts_with('<') {
            self.warn(
                option,
                "从本地文件读取表单内容（<）无法静态转换，已跳过该字段",
            );
            return;
        }
        if let Some(file_rest) = rest.strip_prefix('@') {
            let mut segments = file_rest.split(';');
            let path = segments.next().unwrap_or("").to_string();
            if path.is_empty() || path == "-" {
                self.warn(option, "不支持表单文件路径为空或从标准输入（@-）读取");
                return;
            }
            let mut content_type = None;
            for modifier in segments {
                if modifier.is_empty() {
                    continue;
                }
                if let Some(value) = modifier.strip_prefix("type=") {
                    if value.is_empty() {
                        self.warn(option, "formdata type= 修饰符为空");
                    } else {
                        content_type = Some(value.to_string());
                    }
                } else {
                    self.warn(option, format!("不支持的 formdata 修饰符: {modifier}"));
                }
            }
            self.forms.push(FormPart::File {
                key: key.to_string(),
                path,
                enabled: true,
                content_type,
            });
            return;
        }

        // Text field: curl recognises `;type=`, `;filename=`, `;headers=` and
        // `;encoder=` modifiers after the value. Preserve everything before the
        // earliest modifier marker as the literal value.
        let markers = [";type=", ";filename=", ";headers=", ";encoder="];
        let earliest = markers
            .iter()
            .filter_map(|marker| rest.find(marker).map(|position| (position, *marker)))
            .min_by_key(|(position, _)| *position);
        let mut value = rest.to_string();
        if let Some((position, _)) = earliest {
            value = rest[..position].to_string();
            for modifier in rest[position..].split(';').filter(|part| !part.is_empty()) {
                self.warn(option, format!("不支持的 formdata 修饰符: {modifier}"));
            }
        }
        self.forms.push(FormPart::Field {
            key: key.to_string(),
            value,
            enabled: true,
        });
    }

    fn handle_long(&mut self, name: &str, value: Option<String>) {
        match name {
            "--url" => self.urls.push(value.unwrap_or_default()),
            "--request" => self.set_method(&value.unwrap_or_default()),
            "--header" => self.add_header_raw(&value.unwrap_or_default()),
            "--data" | "--data-ascii" => {
                self.saw_data = true;
                self.add_data(value.unwrap_or_default(), true, name);
            }
            "--data-raw" => {
                self.saw_data = true;
                self.add_data(value.unwrap_or_default(), false, name);
            }
            "--data-binary" => {
                self.saw_data = true;
                self.add_data(value.unwrap_or_default(), true, name);
            }
            "--data-urlencode" => {
                self.saw_data = true;
                self.add_data_urlencode(&value.unwrap_or_default());
            }
            "--form" => {
                self.saw_form = true;
                self.add_form(&value.unwrap_or_default(), false);
            }
            "--form-string" => {
                self.saw_form = true;
                self.add_form(&value.unwrap_or_default(), true);
            }
            "--user" => self.add_user(&value.unwrap_or_default()),
            "--user-agent" => {
                let value = value.unwrap_or_default();
                self.headers.push(Param::new("User-Agent", value));
            }
            "--referer" => {
                let value = value.unwrap_or_default();
                self.headers.push(Param::new("Referer", value));
            }
            "--get" => self.get = true,
            "--head" => self.head = true,
            // Response-display-only flags: they never change the outgoing request.
            "--silent"
            | "--show-error"
            | "--verbose"
            | "--include"
            | "--no-progress-meter"
            | "--progress-bar"
            | "--fail"
            | "--fail-with-body"
            | "--globoff" => {}
            other => self.warn(
                other,
                "不支持的 cURL 选项，无法等价转换，请求已标记为阻止发送",
            ),
        }
    }

    fn handle_short(&mut self, c: char, value: Option<String>) {
        match c {
            'X' => self.set_method(&value.unwrap_or_default()),
            'H' => self.add_header_raw(&value.unwrap_or_default()),
            'd' => {
                self.saw_data = true;
                self.add_data(value.unwrap_or_default(), true, "-d");
            }
            'F' => {
                self.saw_form = true;
                self.add_form(&value.unwrap_or_default(), false);
            }
            'u' => self.add_user(&value.unwrap_or_default()),
            'A' => {
                let value = value.unwrap_or_default();
                self.headers.push(Param::new("User-Agent", value));
            }
            'e' => {
                let value = value.unwrap_or_default();
                self.headers.push(Param::new("Referer", value));
            }
            'G' => self.get = true,
            'I' => self.head = true,
            // Response-display-only flags.
            's' | 'S' | 'v' | 'i' | 'f' | 'g' => {}
            'L' => self.warn(
                "-L/--location",
                "不支持自动跟随重定向，请求已标记为阻止发送",
            ),
            'k' => self.warn(
                "-k/--insecure",
                "不支持关闭 TLS 证书校验，请求已标记为阻止发送",
            ),
            other => self.warn(
                format!("-{other}"),
                "不支持的 cURL 选项，无法等价转换，请求已标记为阻止发送",
            ),
        }
    }

    fn finish(mut self) -> Result<CurlImport> {
        if self.urls.is_empty() {
            return Err(KitepostError::input(
                "cURL 命令缺少 URL（可使用位置参数或 --url 指定）",
            ));
        }
        if self.urls.len() > 1 {
            self.warn(
                "url",
                format!(
                    "包含 {} 个 URL，仅支持导入单个请求，已保留第一个",
                    self.urls.len()
                ),
            );
            self.urls.truncate(1);
        }
        let first_url = self.urls.remove(0);
        let (base_url, mut query) = split_url_query(&first_url);
        if base_url.trim().is_empty() {
            return Err(KitepostError::input("cURL 命令中的 URL 为空"));
        }

        if self.get && (self.saw_form || !self.forms.is_empty()) {
            self.warn(
                "-G/--get",
                "同时使用 -G/--get 与 -F/--form 无法等价转换，请求已标记为阻止发送",
            );
        }

        if self.get {
            let pieces = std::mem::take(&mut self.data);
            for piece in pieces {
                match piece {
                    DataPiece::Raw(text) => {
                        for segment in text.split('&') {
                            if segment.is_empty() {
                                continue;
                            }
                            let (key, value) = match segment.split_once('=') {
                                Some((key, value)) => (form_decode(key), form_decode(value)),
                                None => (form_decode(segment), String::new()),
                            };
                            query.push(Param {
                                key,
                                value,
                                enabled: true,
                                secret: false,
                            });
                        }
                    }
                    DataPiece::UrlEncoded {
                        name: Some(name),
                        content,
                    } => {
                        if name.is_empty() {
                            self.warn(
                                "--data-urlencode",
                                "无法等价表示空名称的 --data-urlencode 查询参数",
                            );
                            continue;
                        }
                        query.push(Param {
                            key: name,
                            value: content,
                            enabled: true,
                            secret: false,
                        });
                    }
                    DataPiece::UrlEncoded { name: None, .. } => {
                        self.warn(
                            "--data-urlencode",
                            "无法等价表示无名称的 --data-urlencode 查询参数",
                        );
                    }
                }
            }
        }

        let method = if let Some(method) = self.method_override {
            method
        } else if self.head {
            HttpMethod::Head
        } else if self.get && !self.saw_form {
            HttpMethod::Get
        } else if !self.forms.is_empty() || !self.data.is_empty() || self.saw_form || self.saw_data
        {
            HttpMethod::Post
        } else {
            HttpMethod::Get
        };

        let explicit_content_type = self
            .headers
            .iter()
            .rev()
            .find(|header| header.enabled && header.key.eq_ignore_ascii_case("content-type"))
            .map(|header| header.value.clone());

        let body = if !self.forms.is_empty() {
            if !self.data.is_empty() {
                self.warn(
                    "-F/--form",
                    "同时使用 -F/--form 与 -d/--data 无法等价转换，仅保留 multipart 表单",
                );
            }
            RequestBody::Multipart {
                parts: self.forms.clone(),
            }
        } else if self.get {
            RequestBody::None
        } else if !self.data.is_empty() {
            build_data_body(&self.data, explicit_content_type.as_deref())
        } else {
            RequestBody::None
        };

        let mut warnings = Vec::new();
        for warning in std::mem::take(&mut self.warnings) {
            if !warnings.iter().any(|existing: &CurlWarning| {
                existing.option == warning.option && existing.reason == warning.reason
            }) {
                warnings.push(warning);
            }
        }
        let blocked = !warnings.is_empty();

        let mut request = Request::new("cURL 导入", method, base_url);
        request.query = query;
        request.headers = self.headers;
        request.body = body;
        request.auth = self.auth;

        Ok(CurlImport {
            request,
            warnings,
            blocked,
        })
    }
}

// ---------------------------------------------------------------------------
// Parsing helpers
// ---------------------------------------------------------------------------

fn percent_decode(input: &str) -> String {
    percent_encoding::percent_decode_str(input)
        .decode_utf8_lossy()
        .into_owned()
}

fn form_decode(input: &str) -> String {
    percent_decode(&input.replace('+', " "))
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

fn try_parse_form_pairs(text: &str) -> Option<Vec<Param>> {
    let mut params = Vec::new();
    for segment in text.split('&') {
        if segment.is_empty() {
            return None;
        }
        let (key, value) = segment.split_once('=')?;
        if key.is_empty() {
            return None;
        }
        params.push(Param {
            key: form_decode(key),
            value: form_decode(value),
            enabled: true,
            secret: false,
        });
    }
    if params.is_empty() {
        None
    } else {
        Some(params)
    }
}

fn guess_content_type_from_body() -> &'static str {
    "application/x-www-form-urlencoded"
}

fn build_data_body(pieces: &[DataPiece], explicit_content_type: Option<&str>) -> RequestBody {
    let rendered: Vec<String> = pieces
        .iter()
        .map(|piece| match piece {
            DataPiece::Raw(text) => text.clone(),
            DataPiece::UrlEncoded {
                name: Some(name),
                content,
            } => format!("{name}={}", encode_component(content)),
            DataPiece::UrlEncoded {
                name: None,
                content,
            } => encode_component(content),
        })
        .collect();
    let text = rendered.join("&");
    let content_type = explicit_content_type
        .map(|value| value.to_string())
        .unwrap_or_else(|| guess_content_type_from_body().to_string());
    let media_type = content_type.split(';').next().unwrap_or("").trim();
    if media_type.eq_ignore_ascii_case("application/x-www-form-urlencoded") {
        if text.is_empty() {
            return RequestBody::UrlEncoded { params: Vec::new() };
        }
        if let Some(params) = try_parse_form_pairs(&text) {
            return RequestBody::UrlEncoded { params };
        }
    }
    RequestBody::Raw { content_type, text }
}

/// Parse a pasted cURL command into an editable request.
///
/// The parser is purely lexical/grammatical: it never invokes a shell and
/// never reads local files. `-X`, URL/`--url`, `-H`, `-d/--data*`, `-F`,
/// `--form-string`, `-u`, `-G`, `-A`, `-e`, `-I`, `-G` and line continuations
/// are supported; anything else is reported in `warnings` and marks the
/// result as blocked.
pub fn parse_curl(command: &str) -> Result<CurlImport> {
    let mut warnings = Vec::new();
    let tokens = lex(command, &mut warnings);
    let Some(first) = tokens.first() else {
        return Err(KitepostError::input("cURL 命令为空"));
    };
    let program = first
        .rsplit(|c| c == '/' || c == '\\')
        .next()
        .unwrap_or(first)
        .to_ascii_lowercase();
    if program != "curl" && program != "curl.exe" {
        return Err(KitepostError::input(format!(
            "cURL 命令必须以 curl 开头，实际为 {first}"
        )));
    }

    let mut parser = Parser::new();
    parser.warnings.extend(warnings);

    let mut index = 1usize;
    let mut end_of_options = false;
    while index < tokens.len() {
        let token = tokens[index].clone();
        index += 1;
        if end_of_options {
            parser.urls.push(token);
            continue;
        }
        if token == "--" {
            end_of_options = true;
            continue;
        }
        if token == "&" {
            parser.warn("&", "包含后台运行符 &，无法等价表示");
            continue;
        }
        if token.starts_with("--") {
            let (name, inline_value) = match token.split_once('=') {
                Some((name, value)) => (name.to_string(), Some(value.to_string())),
                None => (token.clone(), None),
            };
            let takes_arg = long_takes_arg(&name);
            let value = if let Some(value) = inline_value {
                Some(value)
            } else if takes_arg {
                let Some(next) = tokens.get(index) else {
                    return Err(KitepostError::input(format!("选项 {name} 缺少参数值")));
                };
                index += 1;
                Some(next.clone())
            } else {
                None
            };
            parser.handle_long(&name, value);
        } else if token.starts_with('-') && token.len() > 1 {
            let body: Vec<char> = token[1..].chars().collect();
            let mut cursor = 0usize;
            while cursor < body.len() {
                let c = body[cursor];
                cursor += 1;
                let takes_arg = short_takes_arg(c);
                let value = if takes_arg {
                    if cursor < body.len() {
                        let rest: String = body[cursor..].iter().collect();
                        cursor = body.len();
                        Some(rest)
                    } else {
                        let Some(next) = tokens.get(index) else {
                            return Err(KitepostError::input(format!("选项 -{c} 缺少参数值")));
                        };
                        index += 1;
                        Some(next.clone())
                    }
                } else {
                    None
                };
                parser.handle_short(c, value);
            }
        } else {
            parser.urls.push(token);
        }
    }

    parser.finish()
}

/// Alias for [`parse_curl`] with clearer intent for callers that treat the
/// result as an import operation.
pub fn import_curl(command: &str) -> Result<CurlImport> {
    parse_curl(command)
}

// ---------------------------------------------------------------------------
// Export
// ---------------------------------------------------------------------------

pub(crate) fn encode_component(input: &str) -> String {
    // Keep `{{...}}` readable so variable references survive export/import.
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

fn posix_quote(value: &str) -> String {
    if value.is_empty() {
        return "''".to_string();
    }
    let safe = value.chars().all(|c| {
        c.is_ascii_alphanumeric()
            || matches!(c, '_' | '-' | '.' | '/' | ':' | '@' | '%' | '+' | ',' | '=')
    });
    if safe {
        return value.to_string();
    }
    let mut out = String::with_capacity(value.len() + 2);
    out.push('\'');
    for ch in value.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

pub(crate) fn build_full_url(url: &str, path_params: &[Param], query: &[Param]) -> String {
    let substituted = crate::template::substitute_path_params_for_snippet(url, path_params);
    let pairs: Vec<String> = query
        .iter()
        .filter(|param| param.enabled)
        .map(|param| {
            format!(
                "{}={}",
                encode_component(&param.key),
                encode_component(&param.value)
            )
        })
        .collect();
    if pairs.is_empty() {
        substituted
    } else if substituted.contains('?') {
        format!("{substituted}&{}", pairs.join("&"))
    } else {
        format!("{substituted}?{}", pairs.join("&"))
    }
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

/// Export a request as a copyable cURL command with secrets redacted (default).
///
/// `{{variable}}` references are preserved and every argument is quoted using
/// POSIX single-quote rules so the command is safe to paste into a shell.
pub fn export_curl(request: &Request) -> String {
    export_curl_with_options(request, CurlExportOptions::default())
}

/// Export a request as a copyable cURL command.
pub fn export_curl_with_options(request: &Request, options: CurlExportOptions) -> String {
    export_curl_with_context(request, &request.auth, &Redactor::new(), options)
}

/// Export a request as a copyable cURL command using a resolved effective auth
/// configuration and workspace/session redactor.
pub fn export_curl_with_context(
    request: &Request,
    effective_auth: &Auth,
    redactor: &Redactor,
    options: CurlExportOptions,
) -> String {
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
    let mut basic_auth: Option<String> = None;

    match &sanitized.auth {
        Auth::Inherit | Auth::None => {}
        Auth::Basic { username, password } => {
            headers.retain(|(key, _)| !key.eq_ignore_ascii_case("authorization"));
            basic_auth = Some(format!("{username}:{password}"));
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
            let trimmed_key = key.trim();
            if !trimmed_key.is_empty() {
                match location {
                    crate::model::ApiKeyLocation::Header => {
                        upsert_header(&mut headers, trimmed_key.to_string(), value.clone());
                    }
                    crate::model::ApiKeyLocation::Query => {
                        upsert_query(&mut query, trimmed_key.to_string(), value.clone());
                    }
                }
            }
        }
    }

    let has_explicit_content_type = headers
        .iter()
        .any(|(key, _)| key.eq_ignore_ascii_case("content-type"));
    let mut body_headers: Vec<(String, String)> = Vec::new();
    let mut data_args: Vec<String> = Vec::new();

    match &sanitized.body {
        RequestBody::None => {}
        RequestBody::Raw { content_type, text } => {
            // curl's own default for data flags is
            // application/x-www-form-urlencoded; only emit an explicit header
            // for non-default content types.
            if !content_type.is_empty()
                && !has_explicit_content_type
                && !content_type.eq_ignore_ascii_case("application/x-www-form-urlencoded")
            {
                body_headers.push(("Content-Type".to_string(), content_type.clone()));
            }
            data_args.push("--data-raw".to_string());
            data_args.push(posix_quote(text));
        }
        RequestBody::UrlEncoded { params } => {
            let pairs: Vec<String> = params
                .iter()
                .filter(|param| param.enabled)
                .map(|param| {
                    format!(
                        "{}={}",
                        encode_component(&param.key),
                        encode_component(&param.value)
                    )
                })
                .collect();
            data_args.push("-d".to_string());
            data_args.push(posix_quote(&pairs.join("&")));
        }
        RequestBody::Multipart { parts } => {
            // Match http::prepare_request_with_auth: drop any manual
            // Content-Type header so curl emits a valid multipart/form-data
            // boundary via -F/--form-string.
            headers.retain(|(key, _)| !key.eq_ignore_ascii_case("content-type"));
            for part in parts.iter().filter(|part| part.is_enabled()) {
                match part {
                    FormPart::Field { key, value, .. } => {
                        let needs_literal = value.starts_with('@')
                            || value.starts_with('<')
                            || value.contains(";type=")
                            || value.contains(";filename=")
                            || value.contains(";headers=")
                            || value.contains(";encoder=");
                        if needs_literal {
                            data_args.push("--form-string".to_string());
                        } else {
                            data_args.push("-F".to_string());
                        }
                        data_args.push(posix_quote(&format!("{key}={value}")));
                    }
                    FormPart::File {
                        key,
                        path,
                        content_type,
                        ..
                    } => {
                        let mut spec = format!("{key}=@{path}");
                        if let Some(content_type) = content_type {
                            if !content_type.is_empty() {
                                spec.push_str(&format!(";type={content_type}"));
                            }
                        }
                        data_args.push("-F".to_string());
                        data_args.push(posix_quote(&spec));
                    }
                }
            }
        }
        RequestBody::Binary { path, content_type } => {
            if !has_explicit_content_type {
                let resolved_ct = content_type
                    .as_deref()
                    .map(str::trim)
                    .filter(|ct| !ct.is_empty())
                    .unwrap_or_else(|| crate::http::infer_binary_content_type(path));
                body_headers.push(("Content-Type".to_string(), resolved_ct.to_string()));
            }
            data_args.push("--data-binary".to_string());
            data_args.push(posix_quote(&format!("@{path}")));
        }
    }

    let full_url = build_full_url(&sanitized.url, &sanitized.path_params, &query);

    let mut args: Vec<String> = Vec::new();
    args.push("curl".to_string());
    args.push("-X".to_string());
    args.push(posix_quote(sanitized.method.as_str()));
    args.push(posix_quote(&full_url));

    if let Some(credentials) = basic_auth {
        args.push("-u".to_string());
        args.push(posix_quote(&credentials));
    }
    for (key, value) in headers.iter().chain(body_headers.iter()) {
        args.push("-H".to_string());
        args.push(posix_quote(&format!("{key}: {value}")));
    }
    args.extend(data_args);

    args.join(" ")
}
