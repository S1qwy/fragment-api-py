//! Blocking HTTP transport for Fragment with strict origin, redirect, and hash controls.
//!
//! All production constructors enforce HTTPS against `https://fragment.com`, disable
//! automatic redirects, scope cookies to `fragment.com`, and redact secrets in `Debug`.
//! Private Fragment endpoints and hash formats are brittle and documented inline.

use std::collections::HashMap;
use std::fmt;
#[cfg(feature = "mock-http")]
use std::net::SocketAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use reqwest::blocking::{Client, Response};
use reqwest::header::{
    HeaderMap, HeaderName, HeaderValue, ACCEPT, CONTENT_TYPE, COOKIE, LOCATION, ORIGIN, REFERER,
    SET_COOKIE,
};
use reqwest::redirect::Policy;
use serde_json::{json, Value};
use url::{form_urlencoded, Url};

use crate::auth::SessionCookies;
use crate::{Error, Result, Transport};

/// Fixed Fragment hostname enforced on authenticated requests.
pub const FRAGMENT_DOMAIN: &str = "fragment.com";
/// Fixed Fragment HTTPS origin enforced on authenticated requests.
pub const FRAGMENT_BASE_URL: &str = "https://fragment.com";
/// Relative Fragment API endpoint path (private web endpoint; may change upstream).
pub const FRAGMENT_API_PATH: &str = "/api";
/// Default HTTP request timeout matching Python `DEFAULT_TIMEOUT`.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);
/// Default API hash cache TTL matching Python `HASH_TTL`.
pub const HASH_TTL: Duration = Duration::from_secs(120);
/// Maximum attempts for a POST call (initial request + one refresh on explicit `Bad request`).
pub const MAX_HASH_REFRESH_ATTEMPTS: usize = 2;

const INVOICE_LINK_METHODS: &[&str] = &[
    "getBuyStarsLink",
    "getGiftPremiumLink",
    "getGiveawayStarsLink",
    "getGiveawayPremiumLink",
    "getAdsRechargeLink",
    "getGatewayRechargeLink",
];

const REDIRECT_STATUSES: &[u16] = &[301, 302, 303, 307, 308];

/// Validated proxy URL metadata whose `Debug` output never exposes credentials.
#[derive(Clone, PartialEq, Eq)]
pub struct ProxyInfo {
    scheme: String,
    host: String,
    port: u16,
    has_credentials: bool,
    raw_url: String,
}

impl ProxyInfo {
    /// Returns the normalized lowercase proxy scheme.
    pub fn scheme(&self) -> &str {
        &self.scheme
    }

    /// Returns the validated proxy host.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// Returns the validated proxy port.
    pub fn port(&self) -> u16 {
        self.port
    }

    /// Returns whether credentials were supplied in the proxy URL.
    pub fn has_credentials(&self) -> bool {
        self.has_credentials
    }

    /// Returns the raw proxy URL string for client configuration.
    pub fn as_url(&self) -> &str {
        &self.raw_url
    }
}

impl fmt::Debug for ProxyInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProxyInfo")
            .field("scheme", &self.scheme)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("has_credentials", &self.has_credentials)
            .field("url", &"[REDACTED]")
            .finish()
    }
}

/// Validate an HTTP or SOCKS proxy URL without leaking credentials in errors.
///
/// Parity with `FragmentAPI/utils/proxy.py::parse_proxy`.
/// Note: `Cargo.toml` compiles `reqwest` without the `socks` feature, so SOCKS URLs
/// pass syntax validation here but are rejected when constructing a `reqwest` client.
pub fn validate_proxy_url(proxy: &str) -> Result<ProxyInfo> {
    let trimmed = proxy.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_ascii_control()) {
        return Err(Error::Invalid);
    }
    let parsed = Url::parse(trimmed).map_err(|_| Error::Invalid)?;
    let scheme = parsed.scheme().to_ascii_lowercase();
    if !matches!(
        scheme.as_str(),
        "http" | "https" | "socks4" | "socks5" | "socks5h"
    ) {
        return Err(Error::Invalid);
    }
    let host = parsed.host_str().ok_or(Error::Invalid)?.to_string();
    // Python's urlsplit requires an explicit port number in the authority segment.
    let port = extract_explicit_port(trimmed, &parsed).ok_or(Error::Invalid)?;
    if port == 0 {
        return Err(Error::Invalid);
    }
    let has_credentials = !parsed.username().is_empty() || parsed.password().is_some();
    Ok(ProxyInfo {
        scheme,
        host,
        port,
        has_credentials,
        raw_url: trimmed.to_string(),
    })
}

fn extract_explicit_port(raw: &str, parsed: &Url) -> Option<u16> {
    if let Some(port) = parsed.port() {
        return Some(port);
    }
    // `url::Url::port()` returns `None` for default ports (80/443), so inspect the authority.
    let (_, after_scheme) = raw.split_once("://")?;
    let authority = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or(after_scheme);
    let hostport = authority
        .rsplit_once('@')
        .map_or(authority, |(_, right)| right);
    let port_str = if let Some(rest) = hostport.strip_prefix('[') {
        rest.split_once("]:")?.1
    } else {
        hostport.rsplit_once(':')?.1
    };
    if port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    port_str.parse::<u16>().ok()
}

/// Configuration for [`FragmentTransport`]. Redacts secrets in `Debug`.
#[derive(Clone)]
pub struct TransportConfig {
    pub timeout: Duration,
    pub hash_ttl: Duration,
    pub proxy: Option<ProxyInfo>,
    pub cookies: SessionCookies,
}

impl Default for TransportConfig {
    fn default() -> Self {
        Self {
            timeout: DEFAULT_TIMEOUT,
            hash_ttl: HASH_TTL,
            proxy: None,
            cookies: SessionCookies::new(),
        }
    }
}

impl fmt::Debug for TransportConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TransportConfig")
            .field("timeout", &self.timeout)
            .field("hash_ttl", &self.hash_ttl)
            .field("proxy", &self.proxy)
            .field("cookies", &self.cookies)
            .finish()
    }
}

/// Typed classification of Fragment JSON API errors matching Python `raise_api_error`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApiErrorKind {
    KycRequired,
    SessionExpired,
    AlreadySubscribed,
    WalletAlreadyLinked,
    InvoiceExpired,
    InvalidPackage,
    ServerError,
    BelowMinimum {
        minimum: Option<u64>,
    },
    AboveMaximum {
        maximum: Option<u64>,
    },
    AmountRange {
        minimum: Option<u64>,
        maximum: Option<u64>,
    },
    PaidMessageLimit,
    Other,
}

/// Detailed parsed Fragment API error alongside its shared [`Error`] mapping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiErrorDetail {
    pub kind: ApiErrorKind,
    pub error: Error,
    pub message: String,
}

/// Validate that a full URL is strictly `https://fragment.com` on default port 443
/// with no credentials or control characters.
///
/// Parity with `FragmentAPI/utils/http.py::validate_page_url`.
pub fn validate_page_url(raw: &str) -> Result<Url> {
    if raw.is_empty() || raw.chars().any(|c| c.is_ascii_control() || c == '\\') {
        return Err(Error::Invalid);
    }
    let parsed = Url::parse(raw).map_err(|_| Error::Invalid)?;
    if parsed.scheme() != "https"
        || parsed.host_str() != Some(FRAGMENT_DOMAIN)
        || parsed.port().is_some()
        || parsed.port_or_known_default() != Some(443)
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(Error::Invalid);
    }
    Ok(parsed)
}

/// Validate that a caller-supplied path is relative to the fixed Fragment origin.
///
/// Rejects absolute URLs, protocol-relative URLs (`//...`), backslashes, and control chars.
pub fn validate_relative_path(path: &str) -> Result<String> {
    if path.is_empty()
        || !path.starts_with('/')
        || path.starts_with("//")
        || path.chars().any(|c| c.is_ascii_control() || c == '\\')
    {
        return Err(Error::Invalid);
    }
    let base = Url::parse(FRAGMENT_BASE_URL).map_err(|_| Error::Invalid)?;
    let joined = base.join(path).map_err(|_| Error::Invalid)?;
    validate_page_url(joined.as_str())?;
    Ok(path.to_string())
}

/// Validate a redirect `Location` target against the fixed Fragment HTTPS origin.
///
/// Returns `Err(Error::Mismatch)` if the target leaves `https://fragment.com`, changes
/// port, downgrades scheme, or includes userinfo.
pub fn validate_redirect_location(location: &str) -> Result<Url> {
    if location.is_empty() || location.chars().any(|c| c.is_ascii_control() || c == '\\') {
        return Err(Error::Mismatch);
    }
    let base = Url::parse(FRAGMENT_BASE_URL).map_err(|_| Error::Invalid)?;
    let resolved = base.join(location).map_err(|_| Error::Mismatch)?;
    if resolved.scheme() != "https"
        || resolved.host_str() != Some(FRAGMENT_DOMAIN)
        || resolved.port().is_some()
        || resolved.port_or_known_default() != Some(443)
        || !resolved.username().is_empty()
        || resolved.password().is_some()
    {
        return Err(Error::Mismatch);
    }
    Ok(resolved)
}

/// Build request headers for a Fragment API POST request.
pub fn build_api_headers(page_url: &str, cookies: Option<&SessionCookies>) -> Result<HeaderMap> {
    validate_page_url(page_url)?;
    let mut headers = base_ajax_headers(page_url)?;
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/x-www-form-urlencoded; charset=UTF-8"),
    );
    attach_cookie_header(&mut headers, cookies)?;
    Ok(headers)
}

/// Build request headers for a Fragment AJAX page GET request (omits `content-type`).
pub fn build_page_headers(page_url: &str, cookies: Option<&SessionCookies>) -> Result<HeaderMap> {
    validate_page_url(page_url)?;
    let mut headers = base_ajax_headers(page_url)?;
    attach_cookie_header(&mut headers, cookies)?;
    Ok(headers)
}

/// Build request headers for a full HTML page GET request.
pub fn build_get_headers(cookies: Option<&SessionCookies>) -> Result<HeaderMap> {
    let mut headers = HeaderMap::new();
    headers.insert(REFERER, HeaderValue::from_static(FRAGMENT_BASE_URL));
    attach_cookie_header(&mut headers, cookies)?;
    Ok(headers)
}

fn base_ajax_headers(page_url: &str) -> Result<HeaderMap> {
    let mut headers = HeaderMap::new();
    let referer = HeaderValue::from_str(page_url).map_err(|_| Error::Invalid)?;
    headers.insert(
        ACCEPT,
        HeaderValue::from_static("application/json, text/javascript, */*; q=0.01"),
    );
    headers.insert(ORIGIN, HeaderValue::from_static(FRAGMENT_BASE_URL));
    headers.insert(REFERER, referer.clone());
    headers.insert(HeaderName::from_static("x-aj-referer"), referer);
    headers.insert(
        HeaderName::from_static("x-requested-with"),
        HeaderValue::from_static("XMLHttpRequest"),
    );
    headers.insert(
        HeaderName::from_static("sec-fetch-dest"),
        HeaderValue::from_static("empty"),
    );
    headers.insert(
        HeaderName::from_static("sec-fetch-mode"),
        HeaderValue::from_static("cors"),
    );
    headers.insert(
        HeaderName::from_static("sec-fetch-site"),
        HeaderValue::from_static("same-origin"),
    );
    Ok(headers)
}

fn attach_cookie_header(headers: &mut HeaderMap, cookies: Option<&SessionCookies>) -> Result<()> {
    if let Some(cookies) = cookies {
        if !cookies.is_empty() {
            let value =
                HeaderValue::from_str(&cookies.to_header_value()).map_err(|_| Error::Invalid)?;
            headers.insert(COOKIE, value);
        }
    }
    Ok(())
}

/// Extract the hexadecimal Fragment API hash from HTML or escaped JS text.
///
/// Parity with `FragmentAPI/utils/http.py::HASH_RE` (`r"/api\?hash=([a-fA-F0-9]+)"`)
/// after replacing `\/` with `/`.
pub fn extract_api_hash(html: &str) -> Result<String> {
    let normalized = html.replace("\\/", "/");
    let marker = "/api?hash=";
    let mut start = 0;
    while let Some(offset) = normalized[start..].find(marker) {
        let hash_start = start + offset + marker.len();
        let rest = &normalized[hash_start..];
        let hex_len = rest.bytes().take_while(|b| b.is_ascii_hexdigit()).count();
        if hex_len > 0 {
            return Ok(rest[..hex_len].to_string());
        }
        start = hash_start;
    }
    Err(Error::Api)
}

/// Decode the first JSON object following `marker` in HTML/JavaScript text.
///
/// Parity with `FragmentAPI/utils/auth.py::embedded_object` using `serde_json` streaming
/// deserialization (equivalent to Python's `json.JSONDecoder().raw_decode`).
pub fn embedded_object(text: &str, marker: &str) -> Result<Value> {
    let index = text.find(marker).ok_or(Error::Api)?;
    let slice = text[index + marker.len()..].trim_start();
    let value: Value = serde_json::Deserializer::from_str(slice)
        .into_iter::<Value>()
        .next()
        .ok_or(Error::Api)?
        .map_err(|_| Error::Api)?;
    if value.is_object() {
        Ok(value)
    } else {
        Err(Error::Api)
    }
}

/// Unescape common HTML named and numeric character references in API messages.
pub fn unescape_html_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after_amp = &rest[amp + 1..];
        if let Some(semi) = after_amp.find(';') {
            let entity = &after_amp[..semi];
            if let Some(decoded) = decode_html_entity(entity) {
                out.push_str(&decoded);
                rest = &after_amp[semi + 1..];
                continue;
            }
        }
        out.push('&');
        rest = after_amp;
    }
    out.push_str(rest);
    out
}

fn decode_html_entity(entity: &str) -> Option<String> {
    match entity {
        "amp" => Some("&".to_string()),
        "lt" => Some("<".to_string()),
        "gt" => Some(">".to_string()),
        "quot" => Some("\"".to_string()),
        "apos" => Some("'".to_string()),
        "nbsp" => Some("\u{00a0}".to_string()),
        _ if entity.starts_with("#x") || entity.starts_with("#X") => {
            let hex = &entity[2..];
            if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            let code = u32::from_str_radix(hex, 16).ok()?;
            char::from_u32(code).map(|c| c.to_string())
        }
        _ if entity.starts_with('#') => {
            let dec = &entity[1..];
            if dec.is_empty() || !dec.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let code = dec.parse::<u32>().ok()?;
            char::from_u32(code).map(|c| c.to_string())
        }
        _ => None,
    }
}

/// Map an HTTP status code to an error, returning `Ok(())` only for `200 OK`.
pub fn check_http_status(status: u16, location: Option<&str>) -> Result<()> {
    if REDIRECT_STATUSES.contains(&status) {
        if let Some(target) = location {
            // Flag cross-origin / downgraded redirects distinctly from same-origin redirects.
            validate_redirect_location(target)?;
        }
        return Err(Error::Transport);
    }
    match status {
        200 => Ok(()),
        401 | 403 => Err(Error::Unauthorized),
        429 => Err(Error::RateLimited),
        _ => Err(Error::Transport),
    }
}

/// Require a `200 OK` response containing a JSON object.
pub fn parse_json_object(status: u16, body: &str) -> Result<Value> {
    check_http_status(status, None)?;
    let value: Value = serde_json::from_str(body).map_err(|_| Error::Api)?;
    if value.is_object() {
        Ok(value)
    } else {
        Err(Error::Api)
    }
}

/// Parse an AJAX page response or normalize a full HTML response with embedded `ajInit`.
///
/// Parity with `FragmentAPI/utils/http.py::FragmentTransport.page`.
pub fn parse_page_response(status: u16, body: &str) -> Result<Value> {
    check_http_status(status, None)?;
    match serde_json::from_str::<Value>(body) {
        Ok(Value::Object(map)) => Ok(Value::Object(map)),
        Ok(_) => Err(Error::Api),
        Err(_) => {
            let state = embedded_object(body, "ajInit(")
                .ok()
                .and_then(|obj| obj.get("state").cloned())
                .filter(|v| v.is_object())
                .unwrap_or_else(|| json!({}));
            Ok(json!({ "h": body, "s": state }))
        }
    }
}

/// Return whether a Fragment API JSON response explicitly reports `"Bad request"`.
pub fn is_bad_request_error(result: &Value) -> bool {
    result
        .get("error")
        .and_then(value_to_error_text)
        .is_some_and(|text| text.trim().eq_ignore_ascii_case("bad request"))
}

fn value_to_error_text(value: &Value) -> Option<String> {
    match value {
        Value::Null | Value::Bool(false) => None,
        Value::String(s) if s.is_empty() => None,
        Value::String(s) => Some(s.clone()),
        Value::Bool(true) => Some("true".to_string()),
        other => Some(other.to_string()),
    }
}

/// Inspect a Fragment JSON response and classify any known application error.
///
/// Parity with `FragmentAPI/utils/http.py::raise_api_error`.
pub fn inspect_api_error(result: &Value, method: Option<&str>) -> Option<ApiErrorDetail> {
    if method == Some("initAdsRechargeRequest")
        && result.get("need_verify") == Some(&Value::Bool(true))
    {
        return Some(ApiErrorDetail {
            kind: ApiErrorKind::KycRequired,
            error: Error::Api,
            message: "Fragment requires verification to recharge this Ads account.".to_string(),
        });
    }
    if result.get("need_ton") == Some(&Value::Bool(true)) {
        return Some(ApiErrorDetail {
            kind: ApiErrorKind::SessionExpired,
            error: Error::Unauthorized,
            message: "Fragment requires a connected TON wallet. Refresh stel_ton_token."
                .to_string(),
        });
    }
    let raw = result.get("error").and_then(value_to_error_text)?;
    let message = unescape_html_entities(&raw);
    let lowered = message.to_lowercase();

    if lowered.contains("already subscribed") {
        return Some(ApiErrorDetail {
            kind: ApiErrorKind::AlreadySubscribed,
            error: Error::Api,
            message: "This account is already subscribed to Telegram Premium.".to_string(),
        });
    }
    if method == Some("linkWallet") && lowered.contains("already linked") {
        return Some(ApiErrorDetail {
            kind: ApiErrorKind::WalletAlreadyLinked,
            error: Error::Duplicate,
            message,
        });
    }
    if method.is_some_and(|m| INVOICE_LINK_METHODS.contains(&m))
        && (lowered.contains("session expired") || lowered.contains("invoice expired"))
    {
        return Some(ApiErrorDetail {
            kind: ApiErrorKind::InvoiceExpired,
            error: Error::Expired,
            message,
        });
    }
    if lowered.contains("select one of the star packages") {
        return Some(ApiErrorDetail {
            kind: ApiErrorKind::InvalidPackage,
            error: Error::Invalid,
            message,
        });
    }
    if lowered.contains("server error") {
        return Some(ApiErrorDetail {
            kind: ApiErrorKind::ServerError,
            error: Error::Api,
            message,
        });
    }
    if lowered.contains("you can buy a minimum of") {
        let minimum = parse_limit_after(&lowered, "minimum of").map(|(n, _)| n);
        return Some(ApiErrorDetail {
            kind: ApiErrorKind::BelowMinimum { minimum },
            error: Error::Invalid,
            message,
        });
    }
    if lowered.contains("you can buy up to") || lowered.contains("you can choose up to") {
        let maximum = parse_limit_after(&lowered, "up to").map(|(n, _)| n);
        return Some(ApiErrorDetail {
            kind: ApiErrorKind::AboveMaximum { maximum },
            error: Error::Invalid,
            message,
        });
    }
    if lowered.contains("enter amount from") {
        let (minimum, maximum) = match parse_limit_after(&lowered, "enter amount from") {
            Some((min, rest)) => (Some(min), parse_limit_after(rest, "to").map(|(max, _)| max)),
            None => (None, None),
        };
        return Some(ApiErrorDetail {
            kind: ApiErrorKind::AmountRange { minimum, maximum },
            error: Error::Invalid,
            message,
        });
    }
    if lowered.contains("minimum") && lowered.contains("star") {
        return Some(ApiErrorDetail {
            kind: ApiErrorKind::PaidMessageLimit,
            error: Error::Invalid,
            message,
        });
    }
    Some(ApiErrorDetail {
        kind: ApiErrorKind::Other,
        error: Error::Api,
        message,
    })
}

/// Convert any known Fragment API error in `result` to the shared [`Error`].
pub fn classify_api_error(result: &Value, method: Option<&str>) -> Result<()> {
    match inspect_api_error(result, method) {
        Some(detail) => Err(detail.error),
        None => Ok(()),
    }
}

/// Parse an integer formatted like `[0-9]+(?:[ ,\u{00a0}\u{202f}][0-9]{3})*` following `marker`.
fn parse_limit_after<'a>(text: &'a str, marker: &str) -> Option<(u64, &'a str)> {
    let idx = text.find(marker)?;
    let mut rest = text[idx + marker.len()..].trim_start();
    let digit_len = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digit_len == 0 {
        return None;
    }
    let mut digits = String::with_capacity(digit_len);
    digits.push_str(&rest[..digit_len]);
    rest = &rest[digit_len..];

    loop {
        let mut chars = rest.chars();
        let Some(sep) = chars.next() else {
            break;
        };
        if !matches!(sep, ' ' | ',' | '\u{00a0}' | '\u{202f}') {
            break;
        }
        let after_sep = chars.as_str();
        let group_bytes = after_sep.bytes().take_while(|b| b.is_ascii_digit()).count();
        if group_bytes != 3 {
            break;
        }
        digits.push_str(&after_sep[..3]);
        rest = &after_sep[3..];
    }

    let value = digits.parse::<u64>().ok()?;
    Some((value, rest))
}

#[derive(Clone)]
struct CachedHash {
    value: String,
    fetched_at: Instant,
}

/// Thread-safe blocking Fragment transport with bounded single hash refresh.
///
/// One connection pool, explicit `fragment.com`-scoped cookie jar, and hash cache per client.
/// Network errors on POST are never automatically retried because the server may already have
/// applied the mutation.
pub struct FragmentTransport {
    client: Client,
    request_origin: String,
    hash_ttl: Duration,
    cookies: Mutex<SessionCookies>,
    hashes: Mutex<HashMap<String, CachedHash>>,
    hash_refresh_lock: Mutex<()>,
}

impl fmt::Debug for FragmentTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let cookie_summary = self
            .cookies
            .lock()
            .map(|c| format!("{c:?}"))
            .unwrap_or_else(|_| "<poisoned>".to_string());
        let cached_count = self.hashes.lock().map(|h| h.len()).unwrap_or(0);
        f.debug_struct("FragmentTransport")
            .field("origin", &self.request_origin)
            .field("hash_ttl", &self.hash_ttl)
            .field("cookies", &cookie_summary)
            .field("cached_hashes", &cached_count)
            .finish()
    }
}

impl FragmentTransport {
    /// Create a production transport strictly pinned to `https://fragment.com`.
    pub fn new(config: TransportConfig) -> Result<Self> {
        if config.timeout.is_zero() {
            return Err(Error::Invalid);
        }
        let mut builder = Client::builder()
            .no_proxy()
            .https_only(true)
            .redirect(Policy::none())
            .timeout(config.timeout);

        if let Some(ref proxy) = config.proxy {
            if matches!(proxy.scheme(), "socks4" | "socks5" | "socks5h") {
                // `reqwest` is compiled without the `socks` feature in Cargo.toml.
                return Err(Error::Invalid);
            }
            let req_proxy = reqwest::Proxy::all(proxy.as_url()).map_err(|_| Error::Invalid)?;
            builder = builder.proxy(req_proxy);
        }

        let client = builder.build().map_err(|_| Error::Transport)?;
        Ok(Self {
            client,
            request_origin: FRAGMENT_BASE_URL.to_string(),
            hash_ttl: config.hash_ttl,
            cookies: Mutex::new(config.cookies),
            hashes: Mutex::new(HashMap::new()),
            hash_refresh_lock: Mutex::new(()),
        })
    }

    /// Create a production transport using caller-provided cookies and default settings.
    pub fn with_cookies(cookies: SessionCookies) -> Result<Self> {
        Self::new(TransportConfig {
            cookies,
            ..TransportConfig::default()
        })
    }

    /// Create a transport targeting an explicit loopback socket address for offline contract tests.
    ///
    /// Rejects every non-loopback IP address and disables system proxies and redirects.
    #[doc(hidden)]
    #[cfg(feature = "mock-http")]
    pub fn for_loopback_test(addr: SocketAddr, config: TransportConfig) -> Result<Self> {
        if !addr.ip().is_loopback() || addr.port() == 0 || config.timeout.is_zero() {
            return Err(Error::Invalid);
        }
        let client = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .timeout(config.timeout)
            .build()
            .map_err(|_| Error::Transport)?;
        Ok(Self {
            client,
            request_origin: format!("http://{addr}"),
            hash_ttl: config.hash_ttl,
            cookies: Mutex::new(config.cookies),
            hashes: Mutex::new(HashMap::new()),
            hash_refresh_lock: Mutex::new(()),
        })
    }

    /// Discard all session-bound cached API hashes.
    pub fn invalidate(&self) {
        if let Ok(mut guard) = self.hashes.lock() {
            guard.clear();
        }
    }

    /// Return a cloned snapshot of the current `fragment.com`-scoped cookies.
    pub fn cookies(&self) -> Result<SessionCookies> {
        self.cookies
            .lock()
            .map(|c| c.clone())
            .map_err(|_| Error::Transport)
    }

    /// Set a validated cookie in the transport's `fragment.com` jar.
    pub fn set_cookie(&self, name: &str, value: &str) -> Result<()> {
        let mut guard = self.cookies.lock().map_err(|_| Error::Transport)?;
        guard.set(name, value)
    }

    /// Remove named cookies from the jar and invalidate cached hashes.
    pub fn forget_cookies(&self, names: &[&str]) -> Result<()> {
        {
            let mut guard = self.cookies.lock().map_err(|_| Error::Transport)?;
            guard.remove_many(names);
        }
        self.invalidate();
        Ok(())
    }

    /// Clear all cookies from the jar and invalidate cached hashes.
    pub fn clear_cookies(&self) -> Result<()> {
        {
            let mut guard = self.cookies.lock().map_err(|_| Error::Transport)?;
            guard.clear();
        }
        self.invalidate();
        Ok(())
    }

    /// Fetch or reuse the API hash for a relative Fragment page path.
    pub fn hash(&self, page: &str, force: bool) -> Result<String> {
        let path = validate_relative_path(page)?;
        let _refresh_guard = self
            .hash_refresh_lock
            .lock()
            .map_err(|_| Error::Transport)?;
        if !force {
            let guard = self.hashes.lock().map_err(|_| Error::Transport)?;
            if let Some(cached) = guard.get(&path) {
                if cached.fetched_at.elapsed() < self.hash_ttl {
                    return Ok(cached.value.clone());
                }
            }
        }
        let text = self.get(&path)?;
        let value = extract_api_hash(&text)?;
        let mut guard = self.hashes.lock().map_err(|_| Error::Transport)?;
        guard.insert(
            path,
            CachedHash {
                value: value.clone(),
                fetched_at: Instant::now(),
            },
        );
        Ok(value)
    }

    /// Fetch AJAX page data or normalize a full HTML page response with embedded `ajInit`.
    pub fn page(&self, page: &str) -> Result<Value> {
        let path = validate_relative_path(page)?;
        let canonical_url = format!("{FRAGMENT_BASE_URL}{path}");
        let request_url = format!("{}{path}", self.request_origin);
        let cookies = self.cookies()?;
        let headers = build_page_headers(&canonical_url, Some(&cookies))?;
        let response = self
            .client
            .get(&request_url)
            .headers(headers)
            .send()
            .map_err(|_| Error::Transport)?;
        let (status, body) = self.read_checked_response(response)?;
        parse_page_response(status, &body)
    }

    fn read_checked_response(&self, response: Response) -> Result<(u16, String)> {
        let status = response.status().as_u16();
        let location = response
            .headers()
            .get(LOCATION)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        check_http_status(status, location.as_deref())?;

        // Update cookies strictly on 200 OK responses and only for `fragment.com`.
        let set_cookies: Vec<String> = response
            .headers()
            .get_all(SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .map(str::to_string)
            .collect();
        if !set_cookies.is_empty() {
            let mut guard = self.cookies.lock().map_err(|_| Error::Transport)?;
            for raw in set_cookies {
                let _ = guard.apply_set_cookie(&raw)?;
            }
        }

        use std::io::Read;
        const LIMIT: u64 = 8 * 1024 * 1024;
        let mut body = String::new();
        response
            .take(LIMIT + 1)
            .read_to_string(&mut body)
            .map_err(|_| Error::Transport)?;
        if body.len() as u64 > LIMIT {
            return Err(Error::Transport);
        }
        Ok((status, body))
    }

    fn encode_api_form(method: &str, fields: &[(&str, String)]) -> String {
        let mut encoder = form_urlencoded::Serializer::new(String::new());
        for (key, value) in fields {
            // Caller-supplied fields must never override the explicit `method` argument.
            if *key == "method" {
                continue;
            }
            encoder.append_pair(key, value);
        }
        encoder.append_pair("method", method);
        encoder.finish()
    }
}

impl Transport for FragmentTransport {
    fn forget_session(&self, wallet_only: bool) -> Result<()> {
        if wallet_only {
            self.forget_cookies(&["stel_ton_token"])
        } else {
            self.clear_cookies()
        }
    }

    fn get(&self, path: &str) -> Result<String> {
        let path = validate_relative_path(path)?;
        let request_url = format!("{}{path}", self.request_origin);
        let cookies = self.cookies()?;
        let headers = build_get_headers(Some(&cookies))?;
        let response = self
            .client
            .get(&request_url)
            .headers(headers)
            .send()
            .map_err(|_| Error::Transport)?;
        let (_status, body) = self.read_checked_response(response)?;
        Ok(body)
    }

    fn api(&self, page: &str, method: &str, fields: &[(&str, String)]) -> Result<Value> {
        if method.trim().is_empty()
            || matches!(
                method.trim(),
                "updateLoginCodes" | "toggleLoginCodes" | "terminatePhoneSessions"
            )
        {
            return Err(Error::Invalid);
        }
        let path = validate_relative_path(page)?;
        let canonical_url = format!("{FRAGMENT_BASE_URL}{path}");
        let encoded_body = Self::encode_api_form(method, fields);

        let mut last_result = Value::Null;
        for attempt in 0..MAX_HASH_REFRESH_ATTEMPTS {
            let api_hash = self.hash(&path, attempt == 1)?;
            let request_url = format!("{}{FRAGMENT_API_PATH}?hash={api_hash}", self.request_origin);
            let cookies = self.cookies()?;
            let headers = build_api_headers(&canonical_url, Some(&cookies))?;
            // Network errors on POST are never automatically replayed.
            let response = self
                .client
                .post(&request_url)
                .headers(headers)
                .body(encoded_body.clone())
                .send()
                .map_err(|_| Error::Transport)?;
            let (status, body) = self.read_checked_response(response)?;
            let result = parse_json_object(status, &body)?;
            if !is_bad_request_error(&result) {
                return Ok(result);
            }
            last_result = result;
        }
        Ok(last_result)
    }
}
