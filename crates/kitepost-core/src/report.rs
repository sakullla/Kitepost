//! Text/JSON run reports and exit-code classification.
//!
//! Reports are generated from [`RunReport`] and always rendered through the
//! run's [`Redactor`] so registered secret values (secret-flagged variables,
//! runtime `--secret` injections, auth literals) never appear in terminal
//! output or JSON reports. The JSON schema is intentionally stable for CI:
//!
//! ```json
//! {
//!   "run_id": "…",
//!   "collection_id": "…",
//!   "collection_name": "…",
//!   "environment_id": "…",
//!   "environment_name": "…",
//!   "started_at_ms": 0,
//!   "duration_ms": 0,
//!   "stopped": false,
//!   "summary": { "total": 2, "passed": 2, "failed": 0, … },
//!   "requests": [
//!     {
//!       "request_id": "…",
//!       "name": "Login",
//!       "path": "Collection / Login",
//!       "method": "POST",
//!       "status": "passed",
//!       "request_sent": true,
//!       "http_status": 200,
//!       "duration_ms": 12,
//!       "assertions": [ … ],
//!       "script_errors": [ … ],
//!       "error": { "kind": "…", "message": "…" }
//!     }
//!   ],
//!   "exit_code": 0,
//!   "exit_reason": "全部通过"
//! }
//! ```

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;

use serde_json::Value;

use crate::error::{ErrorKind, KitepostError, Result};
use crate::script::ScriptFailure;
use crate::redact::Redactor;
use crate::runner::{
    redact_assertion, classify_failure_kinds, RequestResult, RequestStatus, RunReport, RunSummary,
};

/// Output format of a report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ReportFormat {
    Text,
    Json,
}

impl ReportFormat {
    pub fn parse(input: &str) -> Result<Self> {
        match input.trim().to_ascii_lowercase().as_str() {
            "text" | "txt" => Ok(Self::Text),
            "json" => Ok(Self::Json),
            other => Err(KitepostError::input(format!(
                "不支持的报告格式: {other}（可选 text 或 json）"
            ))),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Json => "json",
        }
    }
}

/// Stable CLI exit codes (R10).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum ExitCode {
    /// All requests and assertions passed.
    Success = 0,
    /// At least one assertion failed.
    AssertionFailed = 1,
    /// Script exception, unsupported call, timeout or memory limit.
    ScriptFailure = 2,
    /// Request send failure (connection/timeout/TLS/cancelled/stopped run).
    RequestFailed = 3,
    /// Invalid CLI input, workspace, collection, environment or reports.
    InputInvalid = 4,
    /// Missing required variables or preflight validation blocked a send.
    MissingVariable = 5,
}

impl ExitCode {
    pub fn as_i32(self) -> i32 {
        self as i32
    }

    pub fn code(self) -> i32 {
        self as i32
    }

    pub fn reason(self) -> &'static str {
        match self {
            Self::Success => "全部通过",
            Self::AssertionFailed => "断言失败",
            Self::ScriptFailure => "脚本异常或不兼容",
            Self::RequestFailed => "请求发送失败或运行被取消",
            Self::InputInvalid => "输入无效",
            Self::MissingVariable => "缺少必需变量或前置校验未通过",
        }
    }

    /// Map an error raised before/outside a run to the closest CLI exit code.
    pub fn from_error(error: &KitepostError) -> Self {
        match error.kind {
            ErrorKind::MissingVariable | ErrorKind::Template => Self::MissingVariable,
            ErrorKind::Script => Self::ScriptFailure,
            ErrorKind::Http | ErrorKind::Timeout | ErrorKind::Tls | ErrorKind::Cancelled => {
                Self::RequestFailed
            }
            ErrorKind::Input
            | ErrorKind::NotFound
            | ErrorKind::Conflict
            | ErrorKind::CorruptData
            | ErrorKind::Io
            | ErrorKind::Auth
            | ErrorKind::Unsupported
            | ErrorKind::Internal => Self::InputInvalid,
        }
    }

    /// Parse a numeric exit code (useful for tests and wrappers).
    pub fn from_i32(code: i32) -> Option<Self> {
        match code {
            0 => Some(Self::Success),
            1 => Some(Self::AssertionFailed),
            2 => Some(Self::ScriptFailure),
            3 => Some(Self::RequestFailed),
            4 => Some(Self::InputInvalid),
            5 => Some(Self::MissingVariable),
            _ => None,
        }
    }
}

/// Classify the exit code of a run.
///
/// Multiple failure categories are resolved with the priority documented in
/// the technical solution: script (2) → request send/cancel (3) → missing
/// variable/preflight (5) → assertion (1). Input errors (4) are produced by
/// the CLI before a run starts.
pub fn classify_exit(report: &RunReport) -> ExitCode {
    let kinds = classify_failure_kinds(report);
    if kinds.script {
        ExitCode::ScriptFailure
    } else if kinds.request_failed {
        ExitCode::RequestFailed
    } else if kinds.missing_variable {
        ExitCode::MissingVariable
    } else if kinds.assertion {
        ExitCode::AssertionFailed
    } else {
        ExitCode::Success
    }
}

/// Render a report in the requested format.
pub fn render(report: &RunReport, format: ReportFormat) -> Result<String> {
    match format {
        ReportFormat::Text => Ok(render_text(report)),
        ReportFormat::Json => render_json(report),
    }
}

fn error_to_text(error: &KitepostError, redactor: &Redactor) -> String {
    let redacted = error.clone().redacted(redactor);
    let mut text = format!("[{}] {}", redacted.kind.as_str(), redacted.message);
    let mut context = Vec::new();
    if let Some(path) = &redacted.path {
        context.push(format!("路径: {path}"));
    }
    if let Some(stage) = &redacted.stage {
        context.push(format!("阶段: {stage}"));
    }
    if let Some(call) = &redacted.call {
        context.push(format!("调用: {call}"));
    }
    if !context.is_empty() {
        text.push_str("（");
        text.push_str(&context.join("，"));
        text.push('）');
    }
    text
}

fn script_failure_to_text(failure: &ScriptFailure, redactor: &Redactor) -> String {
    let mut text = format!(
        "阶段 {}（第 {} 个脚本）: {}",
        failure.stage.as_str(),
        failure.script_index + 1,
        redactor.redact(&failure.message)
    );
    if let Some(call) = &failure.call {
        text.push_str(&format!(" [调用: {}]", redactor.redact(call)));
    }
    if let Some(label) = &failure.script_label {
        text.push_str(&format!(" [层: {}]", redactor.redact(label)));
    }
    text
}

fn value_to_text(value: &Value, redactor: &Redactor) -> String {
    let redacted = redactor.redact_json(value);
    serde_json::to_string(&redacted).unwrap_or_else(|_| redacted.to_string())
}

fn assertion_to_line(
    assertion: &crate::script::AssertionResult,
    redactor: &Redactor,
) -> String {
    let assertion = redact_assertion(assertion, redactor);
    if assertion.passed {
        format!("[通过] {}", assertion.name)
    } else {
        let mut text = format!("[失败] {}", assertion.name);
        if let Some(message) = &assertion.message {
            text.push_str(&format!(": {message}"));
        }
        let mut details = Vec::new();
        if let Some(expected) = &assertion.expected {
            details.push(format!("期望: {}", value_to_text(expected, redactor)));
        }
        if let Some(actual) = &assertion.actual {
            details.push(format!("实际: {}", value_to_text(actual, redactor)));
        }
        if let Some(diff) = &assertion.diff {
            details.push(format!("差异: {diff}"));
        }
        if !details.is_empty() {
            text.push_str("（");
            text.push_str(&details.join("；"));
            text.push('）');
        }
        text
    }
}

fn render_request_text(result: &RequestResult, redactor: &Redactor, out: &mut String) {
    let path = redactor.redact(&result.path);
    let status = result.status.label();
    if result.status == RequestStatus::NotExecuted {
        let _ = writeln!(
            out,
            "[{status}] {path} ({}, 未发送)",
            result.method.as_str()
        );
        return;
    }
    let http = match result.http_status {
        Some(code) => format!("HTTP {code}"),
        None => "无响应".to_string(),
    };
    let _ = writeln!(
        out,
        "[{status}] {path} ({}, {http}, {} ms)",
        result.method.as_str(),
        result.duration_ms
    );

    if let Some(error) = &result.error {
        let _ = writeln!(out, "  错误: {}", error_to_text(error, redactor));
    }
    if !result.script_errors.is_empty() {
        let _ = writeln!(out, "  脚本错误:");
        for failure in &result.script_errors {
            let _ = writeln!(out, "    - {}", script_failure_to_text(failure, redactor));
        }
    }
    if !result.assertions.is_empty() {
        let _ = writeln!(out, "  断言:");
        for assertion in &result.assertions {
            let _ = writeln!(out, "    - {}", assertion_to_line(assertion, redactor));
        }
    }
}

/// Render a human-readable text report. All secret values are redacted.
pub fn render_text(report: &RunReport) -> String {
    let redactor = &report.redactor;
    let mut out = String::new();
    let summary: &RunSummary = &report.summary;
    let exit = classify_exit(report);

    let _ = writeln!(out, "Kitepost 运行报告");
    let _ = writeln!(out, "运行 ID: {}", report.run_id);
    let _ = writeln!(out, "集合: {}", redactor.redact(&report.collection_name));
    match (&report.environment_name, report.environment_id) {
        (Some(name), _) => {
            let _ = writeln!(out, "环境: {}", redactor.redact(name));
        }
        (None, _) => {
            let _ = writeln!(out, "环境: （无）");
        }
    }
    if let Some(folder) = &report.folder {
        let _ = writeln!(out, "文件夹: {}", redactor.redact(folder));
    }
    let _ = writeln!(out, "耗时: {} ms", report.duration_ms);
    let _ = writeln!(
        out,
        "请求: 共 {}（通过 {}，失败 {}，取消 {}，未执行 {}；已发送 {}）",
        summary.total,
        summary.passed,
        summary.failed,
        summary.cancelled,
        summary.not_executed,
        summary.requests_sent
    );
    let _ = writeln!(
        out,
        "断言: 共 {}（通过 {}，失败 {}）",
        summary.assertions_total, summary.assertions_passed, summary.assertions_failed
    );
    let _ = writeln!(out, "脚本错误: {}", summary.script_failures);
    let _ = writeln!(out, "退出码: {}（{}）", exit.as_i32(), exit.reason());
    if report.stopped {
        let _ = writeln!(out, "运行已被停止：未执行后续请求");
    }

    if !report.requests.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(out, "请求明细:");
        for result in &report.requests {
            render_request_text(result, redactor, &mut out);
        }
    }
    out
}

/// Normalize script failure stages in the JSON report to the canonical
/// `pre-request` / `post-response` labels used by `ScriptStage::as_str()` and
/// error messages (the model enum itself serializes as `pre_request`).
fn normalize_script_stages(value: &mut Value) {
    let Some(requests) = value.get_mut("requests").and_then(Value::as_array_mut) else {
        return;
    };
    for request in requests {
        let Some(errors) = request
            .get_mut("script_errors")
            .and_then(Value::as_array_mut)
        else {
            continue;
        };
        for error in errors {
            if let Some(object) = error.as_object_mut() {
                if let Some(Value::String(stage)) = object.get_mut("stage") {
                    let normalized = stage.replace('_', "-");
                    *stage = normalized;
                }
            }
        }
    }
}

/// Render a machine-readable JSON report. Includes `exit_code` and
/// `exit_reason`, and redacts every string value through the run's redactor.
pub fn render_json(report: &RunReport) -> Result<String> {
    let exit = classify_exit(report);
    let value = serde_json::to_value(report).map_err(KitepostError::from)?;
    let mut redacted = report.redactor.redact_json(&value);
    normalize_script_stages(&mut redacted);
    if let Some(object) = redacted.as_object_mut() {
        object.insert("exit_code".to_string(), Value::from(exit.as_i32()));
        object.insert(
            "exit_reason".to_string(),
            Value::from(exit.reason().to_string()),
        );
    }
    let mut text = serde_json::to_string_pretty(&redacted).map_err(KitepostError::from)?;
    text.push('\n');
    Ok(text)
}

/// Atomically write report text to `path` (same-directory temp file + rename).
pub fn write_report_file(path: &Path, content: &str) -> Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;
    let temp_path = parent.join(format!(
        ".kitepost-report-{}-{}.part",
        std::process::id(),
        uuid::Uuid::new_v4()
    ));
    let result = (|| -> Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)?;
        file.write_all(content.as_bytes())?;
        if !content.ends_with('\n') {
            file.write_all(b"\n")?;
        }
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp_path, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp_path);
    }
    result
}
