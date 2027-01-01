//! RFC 6265 Cookie parsing, matching, automatic jar management and optional
//! atomic persistence (`cookies.json`).
//!
//! Zero external cookie crate dependencies are required. The `Set-Cookie`
//! parser serves both the response Cookie inspector (R7) and the automatic
//! Cookie Jar (R11). Sensitive cookie values are registered into [`Redactor`]
//! so they never leak into history, logs, errors or reports.

use std::collections::HashSet;
use std::fs;
use std::net::IpAddr;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use url::Url;

use crate::error::{KitepostError, Result};
use crate::redact::Redactor;
use crate::store::atomic_write_json;

/// Milliseconds since Unix epoch.
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

/// Structured representation of a single HTTP `Set-Cookie` response header.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedSetCookie {
    pub name: String,
    pub value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_age: Option<i64>,
    #[serde(default)]
    pub http_only: bool,
    #[serde(default)]
    pub secure: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub same_site: Option<String>,
}

/// One cookie stored inside a [`CookieJar`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredCookie {
    pub name: String,
    pub value: String,
    /// Lowercased domain without a leading dot.
    pub domain: String,
    /// `true` when the cookie has no `Domain` attribute (host-only match).
    #[serde(default)]
    pub host_only: bool,
    /// Cookie path (always begins with `/`).
    pub path: String,
    /// Expiration timestamp in milliseconds since Unix epoch (`None` = session).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<u64>,
    #[serde(default)]
    pub http_only: bool,
    #[serde(default)]
    pub secure: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub same_site: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct CookieFile {
    #[serde(default)]
    cookies: Vec<StoredCookie>,
}

fn normalize_domain(raw: &str) -> String {
    raw.trim()
        .trim_start_matches('.')
        .trim_end_matches('.')
        .to_ascii_lowercase()
}

fn normalize_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.starts_with('/') {
        "/".to_string()
    } else {
        trimmed.to_string()
    }
}

fn default_path_for_url(url: &Url) -> String {
    let path = url.path();
    if path.is_empty() || !path.starts_with('/') {
        return "/".to_string();
    }
    match path.rfind('/') {
        Some(0) | None => "/".to_string(),
        Some(index) => path[..index].to_string(),
    }
}

fn is_ip_address(host: &str) -> bool {
    let stripped = host.trim_start_matches('[').trim_end_matches(']');
    stripped.parse::<IpAddr>().is_ok()
}

/// RFC 6265 §5.1.3 domain matching.
pub fn domain_matches(host: &str, domain: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let domain = normalize_domain(domain);
    if host.is_empty() || domain.is_empty() {
        return false;
    }
    if host == domain {
        return true;
    }
    if is_ip_address(&host) || is_ip_address(&domain) {
        return false;
    }
    host.ends_with(&domain)
        && host.len() > domain.len()
        && host.as_bytes()[host.len() - domain.len() - 1] == b'.'
}

/// RFC 6265 §5.1.4 path matching.
pub fn path_matches(request_path: &str, cookie_path: &str) -> bool {
    let req_path = if request_path.is_empty() {
        "/"
    } else {
        request_path
    };
    let cookie_path = if cookie_path.is_empty() {
        "/"
    } else {
        cookie_path
    };
    if req_path == cookie_path {
        return true;
    }
    if let Some(rest) = req_path.strip_prefix(cookie_path) {
        if cookie_path.ends_with('/') || rest.starts_with('/') {
            return true;
        }
    }
    false
}

/// Minimum byte length for registering a cookie value into the global
/// substring [`Redactor`]. Shorter cookie values (such as `sid=1` or `sid=abc`)
/// are redacted structurally in `Cookie` headers instead of global substring
/// matching, preventing destructive redaction of unrelated URLs, history
/// snapshots or reports.
pub const MIN_GLOBAL_REDACT_COOKIE_LEN: usize = 8;

/// Returns `true` when a cookie's value should be registered with the global
/// substring [`Redactor`].
///
/// HttpOnly/Secure cookies and cookies with auth/session-like names require at
/// least [`MIN_GLOBAL_REDACT_COOKIE_LEN`] bytes; other cookies require at least
/// 16 bytes so benign preference values do not corrupt unrelated URLs or JSON.
/// Regardless of this predicate, all `Cookie` headers are structurally redacted
/// in `SentRequestSummary`.
pub fn is_sensitive_cookie(cookie: &StoredCookie) -> bool {
    if cookie.value.len() < MIN_GLOBAL_REDACT_COOKIE_LEN {
        return false;
    }
    if cookie.http_only || cookie.secure {
        return true;
    }
    let lower = cookie.name.to_ascii_lowercase();
    const SENSITIVE_NAMES: &[&str] = &[
        "session", "sess", "sid", "token", "auth", "jwt", "secret", "key", "pass", "pwd", "csrf",
        "xsrf", "cred", "oauth", "access", "refresh",
    ];
    if SENSITIVE_NAMES.iter().any(|needle| lower.contains(needle)) {
        return true;
    }
    cookie.value.len() >= 16
}

fn days_from_civil(year: i64, month: u32, day: u32) -> Option<i64> {
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 {
                29
            } else {
                28
            }
        }
        _ => return None,
    };
    if day > max_day {
        return None;
    }
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = month as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + (day as u64) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + (doe as i64) - 719_468)
}

fn parse_month(token: &str) -> Option<u32> {
    if token.len() < 3 {
        return None;
    }
    match token[..3].to_ascii_lowercase().as_str() {
        "jan" => Some(1),
        "feb" => Some(2),
        "mar" => Some(3),
        "apr" => Some(4),
        "may" => Some(5),
        "jun" => Some(6),
        "jul" => Some(7),
        "aug" => Some(8),
        "sep" => Some(9),
        "oct" => Some(10),
        "nov" => Some(11),
        "dec" => Some(12),
        _ => None,
    }
}

fn parse_hms(token: &str) -> Option<(u32, u32, u32)> {
    let mut parts = token.split(':');
    let h: u32 = parts.next()?.parse().ok()?;
    let m: u32 = parts.next()?.parse().ok()?;
    let s: u32 = parts.next()?.parse().ok()?;
    if parts.next().is_some() || h > 23 || m > 59 || s > 59 {
        return None;
    }
    Some((h, m, s))
}

/// Parse an RFC 6265 / HTTP `Expires` date string into milliseconds since
/// the Unix epoch. Dates prior to 1970 clamp to `0` (already expired).
pub fn parse_http_date_ms(input: &str) -> Option<u64> {
    // Tokenize on RFC 6265 delimiters: whitespace, comma, hyphen.
    let tokens: Vec<&str> = input
        .split(|c: char| c.is_ascii_whitespace() || c == ',' || c == '-')
        .filter(|t| !t.is_empty())
        .collect();

    let mut time: Option<(u32, u32, u32)> = None;
    let mut day: Option<u32> = None;
    let mut month: Option<u32> = None;
    let mut year: Option<i64> = None;

    for token in tokens {
        if time.is_none() && token.contains(':') {
            if let Some(hms) = parse_hms(token) {
                time = Some(hms);
                continue;
            }
        }
        if month.is_none() {
            if let Some(m) = parse_month(token) {
                month = Some(m);
                continue;
            }
        }
        if token.bytes().all(|b| b.is_ascii_digit()) {
            if day.is_none() && (1..=2).contains(&token.len()) {
                if let Ok(d) = token.parse::<u32>() {
                    if (1..=31).contains(&d) {
                        day = Some(d);
                        continue;
                    }
                }
            }
            if year.is_none() && (token.len() == 2 || token.len() == 4) {
                if let Ok(mut y) = token.parse::<i64>() {
                    if token.len() == 2 {
                        y += if y >= 70 { 1900 } else { 2000 };
                    }
                    if y >= 1601 {
                        year = Some(y);
                        continue;
                    }
                }
            }
        }
    }

    let (hour, minute, second) = time?;
    let day = day?;
    let month = month?;
    let year = year?;
    let days = days_from_civil(year, month, day)?;
    let secs = days
        .checked_mul(86_400)?
        .checked_add((hour as i64) * 3_600 + (minute as i64) * 60 + (second as i64))?;
    if secs <= 0 {
        Some(0)
    } else {
        Some((secs as u64).saturating_mul(1_000))
    }
}

/// Parse a `Set-Cookie` header value relative to the current wall clock.
pub fn parse_set_cookie(raw: &str) -> Option<ParsedSetCookie> {
    parse_set_cookie_at(raw, now_ms())
}

/// Parse a `Set-Cookie` header value relative to `now_ms`.
pub fn parse_set_cookie_at(raw: &str, now_ms: u64) -> Option<ParsedSetCookie> {
    let mut segments = raw.split(';');
    let first = segments.next()?.trim();
    let (raw_name, raw_value) = first.split_once('=')?;
    let name = raw_name.trim();
    if name.is_empty() {
        return None;
    }
    let value = raw_value.trim().to_string();

    let mut domain: Option<String> = None;
    let mut path: Option<String> = None;
    let mut expires: Option<String> = None;
    let mut expires_ms_from_date: Option<u64> = None;
    let mut max_age: Option<i64> = None;
    let mut http_only = false;
    let mut secure = false;
    let mut same_site: Option<String> = None;

    for segment in segments {
        let segment = segment.trim();
        if segment.is_empty() {
            continue;
        }
        let (attr_name, attr_value) = match segment.split_once('=') {
            Some((k, v)) => (k.trim().to_ascii_lowercase(), Some(v.trim())),
            None => (segment.to_ascii_lowercase(), None),
        };
        match attr_name.as_str() {
            "domain" => {
                if let Some(val) = attr_value {
                    let normalized = normalize_domain(val);
                    if !normalized.is_empty() {
                        domain = Some(normalized);
                    }
                }
            }
            "path" => {
                if let Some(val) = attr_value {
                    if val.starts_with('/') {
                        path = Some(val.to_string());
                    }
                }
            }
            "max-age" => {
                if let Some(val) = attr_value {
                    if let Ok(seconds) = val.parse::<i64>() {
                        max_age = Some(seconds);
                    }
                }
            }
            "expires" => {
                if let Some(val) = attr_value {
                    if !val.is_empty() {
                        expires = Some(val.to_string());
                        if let Some(ms) = parse_http_date_ms(val) {
                            expires_ms_from_date = Some(ms);
                        }
                    }
                }
            }
            "httponly" => {
                http_only = true;
            }
            "secure" => {
                secure = true;
            }
            "samesite" => {
                if let Some(val) = attr_value {
                    if !val.is_empty() {
                        let normalized = match val.to_ascii_lowercase().as_str() {
                            "strict" => "Strict".to_string(),
                            "lax" => "Lax".to_string(),
                            "none" => "None".to_string(),
                            _ => val.to_string(),
                        };
                        same_site = Some(normalized);
                    }
                }
            }
            _ => {}
        }
    }

    // RFC 6265 §5.3 step 3: Max-Age takes precedence over Expires.
    let expires_at_ms = match max_age {
        Some(seconds) if seconds <= 0 => Some(0),
        Some(seconds) => Some(now_ms.saturating_add((seconds as u64).saturating_mul(1_000))),
        None => expires_ms_from_date,
    };

    Some(ParsedSetCookie {
        name: name.to_string(),
        value,
        domain,
        path,
        expires,
        expires_at_ms,
        max_age,
        http_only,
        secure,
        same_site,
    })
}

/// Extract and parse all `Set-Cookie` headers from a response header list.
pub fn parse_set_cookie_headers(headers: &[(String, String)]) -> Vec<ParsedSetCookie> {
    let now = now_ms();
    headers
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("set-cookie"))
        .filter_map(|(_, value)| parse_set_cookie_at(value, now))
        .collect()
}

/// In-memory RFC 6265 Cookie Jar with optional atomic JSON persistence.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CookieJar {
    cookies: Vec<StoredCookie>,
}

impl CookieJar {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_cookies(cookies: Vec<StoredCookie>) -> Self {
        let mut jar = Self::new();
        for cookie in cookies {
            jar.upsert(cookie);
        }
        jar
    }

    pub fn list(&self) -> &[StoredCookie] {
        &self.cookies
    }

    pub fn is_empty(&self) -> bool {
        self.cookies.is_empty()
    }

    pub fn len(&self) -> usize {
        self.cookies.len()
    }

    /// Remove all expired cookies relative to `now_ms`.
    pub fn purge_expired(&mut self, now_ms: u64) -> usize {
        let before = self.cookies.len();
        self.cookies
            .retain(|cookie| cookie.expires_at_ms.map_or(true, |exp| exp > now_ms));
        before - self.cookies.len()
    }

    /// Return all non-expired cookies relative to `now_ms`.
    pub fn list_active(&self, now_ms: u64) -> Vec<StoredCookie> {
        self.cookies
            .iter()
            .filter(|cookie| cookie.expires_at_ms.map_or(true, |exp| exp > now_ms))
            .cloned()
            .collect()
    }

    /// Insert or replace a cookie keyed by `(name, domain, path)`.
    pub fn upsert(&mut self, mut cookie: StoredCookie) {
        cookie.name = cookie.name.trim().to_string();
        cookie.domain = normalize_domain(&cookie.domain);
        cookie.path = normalize_path(&cookie.path);
        if cookie.name.is_empty() || cookie.domain.is_empty() {
            return;
        }
        if let Some(existing) = self.cookies.iter_mut().find(|existing| {
            existing.name == cookie.name
                && existing.domain == cookie.domain
                && existing.path == cookie.path
        }) {
            *existing = cookie;
        } else {
            self.cookies.push(cookie);
        }
    }

    /// Delete one cookie identified by `(domain, path, name)`.
    pub fn delete(&mut self, domain: &str, path: &str, name: &str) -> bool {
        let domain = normalize_domain(domain);
        let path = normalize_path(path);
        let before = self.cookies.len();
        self.cookies.retain(|cookie| {
            !(cookie.domain == domain && cookie.path == path && cookie.name == name)
        });
        self.cookies.len() < before
    }

    /// Delete all cookies belonging to `domain`.
    pub fn clear_domain(&mut self, domain: &str) -> usize {
        let domain = normalize_domain(domain);
        let before = self.cookies.len();
        self.cookies.retain(|cookie| cookie.domain != domain);
        before - self.cookies.len()
    }

    /// Remove all cookies from the jar.
    pub fn clear(&mut self) -> usize {
        let count = self.cookies.len();
        self.cookies.clear();
        count
    }

    /// Store all valid `Set-Cookie` headers received for `request_url`.
    pub fn store_from_headers(&mut self, request_url: &str, response_headers: &[(String, String)]) {
        self.store_from_headers_at(request_url, response_headers, now_ms());
    }

    /// Store all valid `Set-Cookie` headers received for `request_url` at `now_ms`.
    pub fn store_from_headers_at(
        &mut self,
        request_url: &str,
        response_headers: &[(String, String)],
        now_ms: u64,
    ) {
        let Ok(url) = Url::parse(request_url) else {
            return;
        };
        let Some(host) = url.host_str() else {
            return;
        };
        let request_host = host.trim_end_matches('.').to_ascii_lowercase();
        let default_path = default_path_for_url(&url);

        for (header_name, header_value) in response_headers {
            if !header_name.eq_ignore_ascii_case("set-cookie") {
                continue;
            }
            let Some(parsed) = parse_set_cookie_at(header_value, now_ms) else {
                continue;
            };
            let (domain, host_only) = match parsed.domain {
                Some(attr_domain) => {
                    if !domain_matches(&request_host, &attr_domain) {
                        // Reject cross-domain cookie attributes per RFC 6265 §5.3 step 6.
                        continue;
                    }
                    (attr_domain, false)
                }
                None => (request_host.clone(), true),
            };
            let path = parsed.path.unwrap_or_else(|| default_path.clone());

            if parsed.expires_at_ms.is_some_and(|exp| exp <= now_ms) {
                self.delete(&domain, &path, &parsed.name);
                continue;
            }

            self.upsert(StoredCookie {
                name: parsed.name,
                value: parsed.value,
                domain,
                host_only,
                path,
                expires_at_ms: parsed.expires_at_ms,
                http_only: parsed.http_only,
                secure: parsed.secure,
                same_site: parsed.same_site,
            });
        }
    }

    /// Return matching cookies for `request_url` using the current wall clock.
    pub fn matching_for_url(&self, request_url: &str) -> Vec<&StoredCookie> {
        self.matching_for_url_at(request_url, now_ms())
    }

    /// Return matching cookies for `request_url` at `now_ms`, ordered with
    /// longer paths first per RFC 6265 §5.4 step 2.
    pub fn matching_for_url_at(&self, request_url: &str, now_ms: u64) -> Vec<&StoredCookie> {
        let Ok(url) = Url::parse(request_url) else {
            return Vec::new();
        };
        let Some(host) = url.host_str() else {
            return Vec::new();
        };
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        let req_path = url.path();
        let is_https = url.scheme().eq_ignore_ascii_case("https");

        let mut matches: Vec<&StoredCookie> = self
            .cookies
            .iter()
            .filter(|cookie| {
                if cookie.expires_at_ms.is_some_and(|exp| exp <= now_ms) {
                    return false;
                }
                if cookie.secure && !is_https {
                    return false;
                }
                let domain_ok = if cookie.host_only {
                    host == cookie.domain
                } else {
                    domain_matches(&host, &cookie.domain)
                };
                domain_ok && path_matches(req_path, &cookie.path)
            })
            .collect();

        matches.sort_by(|a, b| b.path.len().cmp(&a.path.len()));
        matches
    }

    /// Build the outgoing `Cookie` header value for `request_url`, merging any
    /// manually provided `Cookie` header with manual names taking precedence.
    pub fn cookie_header_for_url(
        &self,
        request_url: &str,
        manual_cookie_header: Option<&str>,
    ) -> Option<String> {
        self.cookie_header_for_url_at(request_url, manual_cookie_header, now_ms())
    }

    /// Build the outgoing `Cookie` header value for `request_url` at `now_ms`.
    pub fn cookie_header_for_url_at(
        &self,
        request_url: &str,
        manual_cookie_header: Option<&str>,
        now_ms: u64,
    ) -> Option<String> {
        let mut pairs: Vec<String> = Vec::new();
        let mut seen_names: HashSet<String> = HashSet::new();

        if let Some(manual) = manual_cookie_header {
            for part in manual.split(';') {
                let trimmed = part.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if let Some((name, _)) = trimmed.split_once('=') {
                    let name = name.trim();
                    if !name.is_empty() {
                        seen_names.insert(name.to_string());
                    }
                }
                pairs.push(trimmed.to_string());
            }
        }

        for cookie in self.matching_for_url_at(request_url, now_ms) {
            if seen_names.contains(&cookie.name) {
                continue;
            }
            pairs.push(format!("{}={}", cookie.name, cookie.value));
        }

        if pairs.is_empty() {
            None
        } else {
            Some(pairs.join("; "))
        }
    }

    /// Register all sensitive cookie values currently in this jar into `redactor`.
    pub fn register_secrets(&self, redactor: &mut Redactor) {
        for cookie in &self.cookies {
            if is_sensitive_cookie(cookie) {
                redactor.register_value(&cookie.value);
            }
        }
    }

    /// Load a persisted cookie jar from `path`. Returns an empty jar if the
    /// file does not exist; returns a corrupt-data error if the file is
    /// unreadable or malformed.
    pub fn load_file(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::new());
        }
        if !path.is_file() {
            return Err(KitepostError::corrupt_data("cookies.json 不是文件")
                .with_path(path.display().to_string()));
        }
        let text = fs::read_to_string(path).map_err(|err| {
            let mut e = KitepostError::from(err);
            e.path = Some(path.display().to_string());
            e
        })?;
        let parsed: CookieFile = serde_json::from_str(&text).map_err(|err| {
            let mut e = KitepostError::from(err);
            e.path = Some(path.display().to_string());
            e
        })?;
        let mut jar = Self::from_cookies(parsed.cookies);
        jar.purge_expired(now_ms());
        Ok(jar)
    }

    /// Atomically persist all non-expired cookies in this jar to `path`.
    pub fn save_file(&self, path: &Path) -> Result<()> {
        let payload = CookieFile {
            cookies: self.list_active(now_ms()),
        };
        atomic_write_json(path, &payload)
    }
}
