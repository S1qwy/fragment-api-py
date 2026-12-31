//! Explicit user-owned session, cookie, and TON Connect / Telegram OAuth contracts.
//!
//! No implicit authentication, shared identity, credential extraction, or live login is
//! performed here. Cryptographic TON Connect proof signing is intentionally abstracted
//! behind [`TonProofSigner`] because `Cargo.toml` does not yet include SHA-256, Ed25519,
//! or base64 dependencies.

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use url::{form_urlencoded, Url};

use crate::transport::{
    classify_api_error, embedded_object, FragmentTransport, FRAGMENT_BASE_URL, FRAGMENT_DOMAIN,
};
use crate::{Error, Result, Transport};

/// Official Telegram OAuth origin used only for explicit interactive login.
pub const TELEGRAM_OAUTH_BASE: &str = "https://oauth.telegram.org";
/// Official Telegram OAuth hostname.
pub const TELEGRAM_OAUTH_HOST: &str = "oauth.telegram.org";
/// Public Fragment Telegram OAuth client ID matching Python `TELEGRAM_PARAMS`.
pub const TELEGRAM_OAUTH_CLIENT_ID: &str = "5444323279";
/// Default total timeout for interactive OAuth matching Python `AUTH_TIMEOUT`.
pub const AUTH_TIMEOUT: Duration = Duration::from_secs(180);
/// Mainnet TON Connect chain identifier.
pub const MAINNET_CHAIN: &str = "-239";

/// Required cookies for Telegram account sessions.
pub const REQUIRED_COOKIE_KEYS: &[&str] = &["stel_ssid", "stel_dt", "stel_token"];
/// Required cookies for Telegram account + connected wallet sessions.
pub const REQUIRED_COOKIE_KEYS_WALLET: &[&str] =
    &["stel_ssid", "stel_dt", "stel_token", "stel_ton_token"];
/// Required cookies produced by TON proof authentication alone.
pub const AUTH_REQUIRED_COOKIE_KEYS: &[&str] = &["stel_ssid", "stel_dt", "stel_ton_token"];

/// Supported TON wallet contract versions matching Python `SUPPORTED_WALLET_VERSIONS`.
pub const SUPPORTED_WALLET_VERSIONS: &[&str] =
    &["V4R2", "V5R1", "HighloadV2", "HighloadV3R1", "WalletTg"];

/// Explicit mnemonic derivation scheme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MnemonicType {
    Ton,
    Multichain,
}

/// Resolve a wallet version name or alias case-insensitively.
///
/// Parity with `FragmentAPI/utils/validation.py::normalize_wallet_version`.
pub fn normalize_wallet_version(version: &str) -> Result<&'static str> {
    match version.trim().to_lowercase().as_str() {
        "v4r2" => Ok("V4R2"),
        "v5r1" => Ok("V5R1"),
        "highloadv2" | "highload v2" | "highload_v2" => Ok("HighloadV2"),
        "highloadv3" | "highloadv3r1" | "highload v3" | "highload_v3" => Ok("HighloadV3R1"),
        "wallettg" | "tg" | "telegram" | "telegram wallet" | "telegram_wallet" | "wallet tg"
        | "wallet_tg" => Ok("WalletTg"),
        _ => Err(Error::Invalid),
    }
}

/// Resolve an explicit mnemonic derivation scheme; `WalletTg` defaults to and requires `Multichain`.
///
/// Parity with `FragmentAPI/utils/validation.py::normalize_mnemonic_type`.
pub fn normalize_mnemonic_type(value: Option<&str>, wallet_version: &str) -> Result<MnemonicType> {
    let version = normalize_wallet_version(wallet_version)?;
    let scheme = match value {
        Some(raw) => match raw.trim().to_ascii_lowercase().as_str() {
            "ton" => MnemonicType::Ton,
            "multichain" => MnemonicType::Multichain,
            _ => return Err(Error::Invalid),
        },
        None if version == "WalletTg" => MnemonicType::Multichain,
        None => MnemonicType::Ton,
    };
    if version == "WalletTg" && scheme != MnemonicType::Multichain {
        return Err(Error::Invalid);
    }
    Ok(scheme)
}

/// User-owned Fragment cookie jar whose `Debug` output always redacts secret values.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct SessionCookies {
    values: BTreeMap<String, String>,
}

impl fmt::Debug for SessionCookies {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let keys: Vec<&str> = self.values.keys().map(String::as_str).collect();
        f.debug_struct("SessionCookies")
            .field("keys", &keys)
            .field("values", &"[REDACTED]")
            .finish()
    }
}

impl SessionCookies {
    /// Create an empty cookie jar.
    pub fn new() -> Self {
        Self::default()
    }

    /// Construct from an explicit map, validating cookie names and values for header safety.
    pub fn from_map(map: BTreeMap<String, String>) -> Result<Self> {
        let mut cookies = Self::new();
        for (name, value) in map {
            cookies.set(&name, &value)?;
        }
        Ok(cookies)
    }

    /// Parse a JSON object string (keys and values must all be strings) or a `Cookie` header.
    ///
    /// Parity with `FragmentAPI/utils/validation.py::parse_cookies`.
    pub fn parse(input: &str) -> Result<Self> {
        let trimmed = input.trim();
        if trimmed.starts_with('{') {
            Self::from_json(trimmed)
        } else {
            Self::from_header(trimmed)
        }
    }

    /// Parse a JSON object whose keys and values are strictly JSON strings.
    pub fn from_json(input: &str) -> Result<Self> {
        let parsed: Value = serde_json::from_str(input).map_err(|_| Error::Unauthorized)?;
        let obj = parsed.as_object().ok_or(Error::Unauthorized)?;
        let mut cookies = Self::new();
        for (key, value) in obj {
            let text = value.as_str().ok_or(Error::Unauthorized)?;
            cookies.set(key, text)?;
        }
        Ok(cookies)
    }

    /// Parse a semicolon-delimited HTTP `Cookie` header value.
    pub fn from_header(header: &str) -> Result<Self> {
        if header.chars().any(|c| c.is_ascii_control()) {
            return Err(Error::Invalid);
        }
        let mut cookies = Self::new();
        for piece in header.split(';') {
            if let Some((name, value)) = piece.trim().split_once('=') {
                cookies.set(name.trim(), value.trim())?;
            }
        }
        Ok(cookies)
    }

    /// Return a cookie value if present.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.values.get(name).map(String::as_str)
    }

    /// Insert or replace a validated cookie entry.
    pub fn set(&mut self, name: &str, value: &str) -> Result<()> {
        validate_cookie_name(name)?;
        validate_cookie_value(value)?;
        self.values.insert(name.to_string(), value.to_string());
        Ok(())
    }

    /// Remove a cookie by name.
    pub fn remove(&mut self, name: &str) -> Option<String> {
        self.values.remove(name)
    }

    /// Remove multiple cookies by name.
    pub fn remove_many(&mut self, names: &[&str]) {
        for name in names {
            self.values.remove(*name);
        }
    }

    /// Remove all cookies.
    pub fn clear(&mut self) {
        self.values.clear();
    }

    /// Return an iterator over cookie names in deterministic sorted order.
    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.values.keys().map(String::as_str)
    }

    /// Return whether the jar contains no cookies.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// Return the number of cookies in the jar.
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// Return whether a non-empty `stel_ton_token` wallet cookie is present.
    pub fn has_ton_token(&self) -> bool {
        self.values
            .get("stel_ton_token")
            .is_some_and(|v| !v.trim().is_empty())
    }

    /// Require every listed cookie key to be present and non-empty after trimming.
    ///
    /// Parity with `FragmentAPI/utils/validation.py::validate_cookie_keys`.
    pub fn validate_keys(&self, required: &[&str]) -> Result<()> {
        if required
            .iter()
            .any(|key| self.values.get(*key).is_none_or(|v| v.trim().is_empty()))
        {
            return Err(Error::Unauthorized);
        }
        Ok(())
    }

    /// Require the full Telegram account cookie set (`stel_ssid`, `stel_dt`, `stel_token`).
    pub fn validate_account(&self) -> Result<()> {
        self.validate_keys(REQUIRED_COOKIE_KEYS)
    }

    /// Require account cookies plus a connected wallet token (`stel_ton_token`).
    pub fn validate_wallet(&self) -> Result<()> {
        self.validate_keys(REQUIRED_COOKIE_KEYS_WALLET)
    }

    /// Require cookies returned by TON proof authentication (`stel_ssid`, `stel_dt`, `stel_ton_token`).
    pub fn validate_auth(&self) -> Result<()> {
        self.validate_keys(AUTH_REQUIRED_COOKIE_KEYS)
    }

    /// Format cookies into a deterministic HTTP `Cookie` header value.
    pub fn to_header_value(&self) -> String {
        self.values
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ")
    }

    /// Apply a single HTTP `Set-Cookie` header if and only if it is scoped to `fragment.com`.
    ///
    /// Returns `Ok(true)` when the cookie jar was updated/deleted, `Ok(false)` when ignored
    /// due to a non-Fragment domain attribute, or `Err(Error::Invalid)` for unsafe headers.
    pub fn apply_set_cookie(&mut self, header_value: &str) -> Result<bool> {
        if header_value.chars().any(|c| c.is_ascii_control()) {
            return Err(Error::Invalid);
        }
        let mut parts = header_value.split(';');
        let first = parts.next().ok_or(Error::Invalid)?.trim();
        let (raw_name, raw_value) = first.split_once('=').ok_or(Error::Invalid)?;
        let name = raw_name.trim();
        let value = raw_value.trim();
        validate_cookie_name(name)?;
        validate_cookie_value(value)?;

        let mut domain_ok = true;
        let mut expired = false;
        for attr in parts {
            let attr = attr.trim();
            if attr.is_empty() {
                continue;
            }
            if let Some((attr_name, attr_val)) = attr.split_once('=') {
                match attr_name.trim().to_ascii_lowercase().as_str() {
                    "domain" => {
                        let normalized =
                            attr_val.trim().trim_start_matches('.').to_ascii_lowercase();
                        if normalized != FRAGMENT_DOMAIN {
                            domain_ok = false;
                        }
                    }
                    "max-age" => {
                        if let Ok(seconds) = attr_val.trim().parse::<i64>() {
                            if seconds <= 0 {
                                expired = true;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }

        if !domain_ok {
            return Ok(false);
        }
        if expired || value.is_empty() {
            self.values.remove(name);
        } else {
            self.values.insert(name.to_string(), value.to_string());
        }
        Ok(true)
    }
}

fn validate_cookie_name(name: &str) -> Result<()> {
    if name.is_empty()
        || !name.bytes().all(|b| {
            b.is_ascii_graphic()
                && !matches!(
                    b,
                    b';' | b'='
                        | b','
                        | b'"'
                        | b'\\'
                        | b'('
                        | b')'
                        | b'<'
                        | b'>'
                        | b'@'
                        | b':'
                        | b'/'
                        | b'['
                        | b']'
                        | b'?'
                        | b'{'
                        | b'}'
                )
        })
    {
        return Err(Error::Invalid);
    }
    Ok(())
}

fn validate_cookie_value(value: &str) -> Result<()> {
    if value.chars().any(|c| c.is_ascii_control() || c == ';') {
        return Err(Error::Invalid);
    }
    Ok(())
}

/// Persistence contract for user-owned Fragment sessions (sync parity with `storage/base.py`).
pub trait SessionStorage: Send + Sync {
    /// Persist a session under a caller-chosen identifier.
    fn save(&self, session_id: &str, cookies: &SessionCookies) -> Result<()>;
    /// Load a previously saved session, returning `Ok(None)` when absent.
    fn load(&self, session_id: &str) -> Result<Option<SessionCookies>>;
    /// Delete a saved session.
    fn delete(&self, session_id: &str) -> Result<()>;
    /// Check whether a session exists.
    fn exists(&self, session_id: &str) -> Result<bool> {
        Ok(self.load(session_id)?.is_some())
    }
}

/// In-memory [`SessionStorage`] suitable for tests and ephemeral caller-owned sessions.
#[derive(Default)]
pub struct InMemorySessionStorage {
    sessions: Mutex<BTreeMap<String, SessionCookies>>,
}

impl fmt::Debug for InMemorySessionStorage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = self.sessions.lock().map(|s| s.len()).unwrap_or(0);
        f.debug_struct("InMemorySessionStorage")
            .field("session_count", &count)
            .field("sessions", &"[REDACTED]")
            .finish()
    }
}

impl InMemorySessionStorage {
    /// Create an empty in-memory session store.
    pub fn new() -> Self {
        Self::default()
    }
}

impl SessionStorage for InMemorySessionStorage {
    fn save(&self, session_id: &str, cookies: &SessionCookies) -> Result<()> {
        if session_id.trim().is_empty() {
            return Err(Error::Invalid);
        }
        let mut guard = self.sessions.lock().map_err(|_| Error::Transport)?;
        guard.insert(session_id.to_string(), cookies.clone());
        Ok(())
    }

    fn load(&self, session_id: &str) -> Result<Option<SessionCookies>> {
        if session_id.trim().is_empty() {
            return Err(Error::Invalid);
        }
        let guard = self.sessions.lock().map_err(|_| Error::Transport)?;
        Ok(guard.get(session_id).cloned())
    }

    fn delete(&self, session_id: &str) -> Result<()> {
        if session_id.trim().is_empty() {
            return Err(Error::Invalid);
        }
        let mut guard = self.sessions.lock().map_err(|_| Error::Transport)?;
        guard.remove(session_id);
        Ok(())
    }
}

/// TON Connect mainnet account metadata supplied explicitly by a caller or signer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TonConnectAccount {
    pub address: String,
    pub chain: String,
    #[serde(rename = "publicKey")]
    pub public_key: String,
    #[serde(rename = "walletStateInit")]
    pub wallet_state_init: String,
}

impl TonConnectAccount {
    /// Validate that the account is complete, targets mainnet (`-239`), and uses a raw address.
    pub fn validate(&self) -> Result<()> {
        if self.chain != MAINNET_CHAIN {
            return Err(Error::Invalid);
        }
        parse_raw_ton_address(&self.address)?;
        if self.public_key.trim().is_empty()
            || !self.public_key.bytes().all(|b| b.is_ascii_hexdigit())
            || self.wallet_state_init.trim().is_empty()
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }
}

/// Domain metadata inside a TON Connect proof payload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TonProofDomain {
    #[serde(rename = "lengthBytes")]
    pub length_bytes: usize,
    pub value: String,
}

/// Signed TON Connect proof object matching Python `_generate_proof`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TonProof {
    pub timestamp: u64,
    pub domain: TonProofDomain,
    pub payload: String,
    pub signature: String,
}

impl TonProof {
    /// Verify domain binding, length metadata, challenge equality, and non-empty signature.
    pub fn validate(&self, expected_challenge: &str, expected_domain: &str) -> Result<()> {
        if self.timestamp == 0 || self.signature.trim().is_empty() {
            return Err(Error::Invalid);
        }
        if self.domain.value != expected_domain {
            return Err(Error::Mismatch);
        }
        if self.domain.length_bytes != self.domain.value.len() {
            return Err(Error::Mismatch);
        }
        if self.payload != expected_challenge {
            return Err(Error::Mismatch);
        }
        Ok(())
    }
}

/// Explicit caller-provided signer for TON Connect domain-bound proof challenges.
///
/// The transport/auth layer never derives keys from raw seed phrases directly.
pub trait TonProofSigner: Send + Sync {
    /// Return the mainnet TON Connect account corresponding to this signer.
    fn account(&self) -> &TonConnectAccount;
    /// Sign a domain-bound proof challenge for `domain` at `timestamp`.
    fn sign_proof(&self, challenge: &str, domain: &str, timestamp: u64) -> Result<TonProof>;
}

/// Build the exact `ton-proof-item-v2/` message bytes hashed during TON Connect proof signing.
///
/// Parity with `FragmentAPI/utils/auth.py::_generate_proof`:
/// `b"ton-proof-item-v2/" + i32_be(workchain) + hash(32B) + u32_le(domain_len) + domain`
/// `+ u64_le(timestamp) + challenge`.
///
/// Note: SHA-256 digesting and Ed25519 signing are intentionally delegated to external
/// [`TonProofSigner`] implementations because cryptographic crates are not in `Cargo.toml`.
pub fn build_ton_proof_message(
    raw_address: &str,
    domain: &str,
    timestamp: u64,
    challenge: &str,
) -> Result<Vec<u8>> {
    if domain != FRAGMENT_DOMAIN || challenge.is_empty() || timestamp == 0 {
        return Err(Error::Invalid);
    }
    let (workchain, addr_hash) = parse_raw_ton_address(raw_address)?;
    let domain_bytes = domain.as_bytes();
    let domain_len = u32::try_from(domain_bytes.len()).map_err(|_| Error::Invalid)?;

    let mut message = Vec::with_capacity(
        b"ton-proof-item-v2/".len() + 4 + 32 + 4 + domain_bytes.len() + 8 + challenge.len(),
    );
    message.extend_from_slice(b"ton-proof-item-v2/");
    message.extend_from_slice(&workchain.to_be_bytes());
    message.extend_from_slice(&addr_hash);
    message.extend_from_slice(&domain_len.to_le_bytes());
    message.extend_from_slice(domain_bytes);
    message.extend_from_slice(&timestamp.to_le_bytes());
    message.extend_from_slice(challenge.as_bytes());
    Ok(message)
}

fn parse_raw_ton_address(address: &str) -> Result<(i32, [u8; 32])> {
    let (wc_str, hex_hash) = address.split_once(':').ok_or(Error::Invalid)?;
    let workchain = wc_str.parse::<i32>().map_err(|_| Error::Invalid)?;
    if hex_hash.len() != 64 || !hex_hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::Invalid);
    }
    let mut hash = [0u8; 32];
    for (i, byte) in hash.iter_mut().enumerate() {
        let pair = &hex_hash[i * 2..i * 2 + 2];
        *byte = u8::from_str_radix(pair, 16).map_err(|_| Error::Invalid)?;
    }
    Ok((workchain, hash))
}

/// Extract the `ton_proof` challenge from the Fragment home page's `Wallet.init(...)` script.
///
/// Parity with `FragmentAPI/utils/auth.py::_proof_on_session`.
pub fn extract_ton_proof_challenge(home_html: &str) -> Result<String> {
    let wallet_data = embedded_object(home_html, "Wallet.init(")?;
    match wallet_data.get("ton_proof").and_then(Value::as_str) {
        Some(challenge) if !challenge.is_empty() => Ok(challenge.to_string()),
        _ => Err(Error::Api),
    }
}

/// Build the TON Connect device metadata JSON object matching Python `constants.py::DEVICE_INFO`.
pub fn device_info_json() -> Value {
    json!({
        "platform": "android",
        "appName": "Tonkeeper",
        "appVersion": "26.07.1",
        "maxProtocolVersion": 2,
        "features": [
            "SendTransaction",
            { "name": "SignData", "types": ["text", "binary", "cell"] },
            { "name": "SendTransaction", "maxMessages": 255 }
        ]
    })
}

/// Execute explicit wallet-ownership authentication via an external [`TonProofSigner`].
///
/// Never runs automatically; callers must invoke this explicitly.
/// Parity with `FragmentAPI/utils/auth.py::_proof_on_session`.
pub fn authenticate_ton_proof(
    transport: &FragmentTransport,
    signer: &dyn TonProofSigner,
    timestamp: u64,
) -> Result<SessionCookies> {
    let account = signer.account();
    account.validate()?;
    transport.set_cookie("stel_dt", "-180")?;

    let home_html = transport.get("/")?;
    let challenge = extract_ton_proof_challenge(&home_html)?;
    let proof = signer.sign_proof(&challenge, FRAGMENT_DOMAIN, timestamp)?;
    proof.validate(&challenge, FRAGMENT_DOMAIN)?;

    let account_json = serde_json::to_string(account).map_err(|_| Error::Invalid)?;
    let device_json = serde_json::to_string(&device_info_json()).map_err(|_| Error::Invalid)?;
    let proof_json = serde_json::to_string(&proof).map_err(|_| Error::Invalid)?;

    let result = transport.api(
        "/",
        "checkTonProofAuth",
        &[
            ("account", account_json),
            ("device", device_json),
            ("proof", proof_json),
        ],
    )?;
    classify_api_error(&result, Some("checkTonProofAuth"))?;

    let cookies = transport.cookies()?;
    cookies.validate_auth()?;
    Ok(cookies)
}

/// Build the official Telegram OAuth query parameters matching Python `TELEGRAM_PARAMS`.
pub fn telegram_oauth_params() -> [(&'static str, String); 6] {
    let return_to = format!("{FRAGMENT_BASE_URL}/");
    [
        ("client_id", TELEGRAM_OAUTH_CLIENT_ID.to_string()),
        ("origin", FRAGMENT_BASE_URL.to_string()),
        ("return_to", return_to.clone()),
        ("scope", "openid profile telegram:bot_access".to_string()),
        ("redirect_uri", return_to),
        ("response_type", "post_message".to_string()),
    ]
}

/// Strictly validate that a URL targets `https://oauth.telegram.org` on port 443 with no userinfo.
pub fn validate_telegram_oauth_url(raw: &str) -> Result<Url> {
    if raw.is_empty() || raw.chars().any(|c| c.is_ascii_control() || c == '\\') {
        return Err(Error::Invalid);
    }
    let parsed = Url::parse(raw).map_err(|_| Error::Invalid)?;
    if parsed.scheme() != "https"
        || parsed.host_str() != Some(TELEGRAM_OAUTH_HOST)
        || parsed.port().is_some()
        || parsed.port_or_known_default() != Some(443)
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return Err(Error::Invalid);
    }
    Ok(parsed)
}

/// Build a validated official Telegram OAuth URL with standard parameters and optional extras.
pub fn build_telegram_oauth_url(path: &str, extra: &[(&str, &str)]) -> Result<Url> {
    if path.is_empty()
        || !path.starts_with('/')
        || path.starts_with("//")
        || path.chars().any(|c| c.is_ascii_control() || c == '\\')
    {
        return Err(Error::Invalid);
    }
    let mut query = form_urlencoded::Serializer::new(String::new());
    for (k, v) in telegram_oauth_params() {
        query.append_pair(k, &v);
    }
    for (k, v) in extra {
        query.append_pair(k, v);
    }
    let full = format!("{TELEGRAM_OAUTH_BASE}{path}?{}", query.finish());
    validate_telegram_oauth_url(&full)
}

/// Interactive Telegram OAuth poll status matching Python `_telegram_login`.
#[derive(Clone, PartialEq, Eq)]
pub enum TelegramLoginStatus {
    Refresh { qtoken: Option<String> },
    Confirmed,
    Consumed,
    Expired,
    Declined,
    Cancelled,
}

/// Parse a Telegram OAuth `/auth/login` JSON response object.
pub fn parse_telegram_login_status(value: &Value) -> Result<TelegramLoginStatus> {
    let obj = value.as_object().ok_or(Error::Api)?;
    match obj.get("status").and_then(Value::as_str) {
        Some("refresh") => Ok(TelegramLoginStatus::Refresh {
            qtoken: obj
                .get("qtoken")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string),
        }),
        Some("confirmed") => Ok(TelegramLoginStatus::Confirmed),
        Some("consumed") => Ok(TelegramLoginStatus::Consumed),
        Some("expired") => Ok(TelegramLoginStatus::Expired),
        Some("declined") => Ok(TelegramLoginStatus::Declined),
        Some("cancelled") => Ok(TelegramLoginStatus::Cancelled),
        _ => Err(Error::Api),
    }
}

/// Extract a QR token from Telegram OAuth HTML (`setToken('...')` or `setToken("...")`).
pub fn extract_qr_token(html: &str) -> Result<String> {
    let marker = "setToken(";
    let idx = html.find(marker).ok_or(Error::Api)?;
    let rest = html[idx + marker.len()..].trim_start();
    let quote = rest.chars().next().ok_or(Error::Api)?;
    if quote != '\'' && quote != '"' {
        return Err(Error::Api);
    }
    let after_quote = &rest[quote.len_utf8()..];
    let end = after_quote.find(quote).ok_or(Error::Api)?;
    let token = &after_quote[..end];
    if token.is_empty() {
        return Err(Error::Api);
    }
    Ok(token.to_string())
}

/// Extract `tgAuthResult=([A-Za-z0-9_-]+)` from Telegram OAuth push HTML.
pub fn extract_tg_auth_result(html: &str) -> Result<String> {
    let marker = "tgAuthResult=";
    let idx = html.find(marker).ok_or(Error::Api)?;
    let rest = &html[idx + marker.len()..];
    let len = rest
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_' || *b == b'-')
        .count();
    if len == 0 {
        return Err(Error::Api);
    }
    Ok(rest[..len].to_string())
}

impl fmt::Debug for TonProof {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TonProof([redacted])")
    }
}
impl fmt::Debug for TelegramLoginStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("TelegramLoginStatus([redacted])")
    }
}

/// A user-owned session. The application supplies storage and handles any
/// interactive OAuth step outside the library.
pub struct StoredSession<'a> {
    storage: &'a dyn SessionStorage,
    id: String,
    transport: FragmentTransport,
}
impl<'a> StoredSession<'a> {
    pub fn from_storage(storage: &'a dyn SessionStorage, id: &str) -> Result<Self> {
        if id.trim().is_empty() {
            return Err(Error::Invalid);
        }
        let cookies = storage.load(id)?.ok_or(Error::Unauthorized)?;
        cookies.validate_account()?;
        Ok(Self {
            storage,
            id: id.into(),
            transport: FragmentTransport::with_cookies(cookies)?,
        })
    }
    pub fn transport(&self) -> &FragmentTransport {
        &self.transport
    }
    pub fn save(&self) -> Result<()> {
        self.storage.save(&self.id, &self.transport.cookies()?)
    }
    pub fn logout(self) -> Result<()> {
        crate::client::Client(&self.transport).session(crate::client::SessionAction::Logout)?;
        self.storage.delete(&self.id)
    }
    pub fn disconnect_wallet(&self) -> Result<()> {
        crate::client::Client(&self.transport)
            .session(crate::client::SessionAction::DisconnectWallet)?;
        self.save()
    }
}
