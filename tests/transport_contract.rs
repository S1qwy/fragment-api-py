//! Offline contract tests for `fragment_api::transport` and `fragment_api::auth`.
//!
//! Uses only synthetic data and a local loopback `TcpListener` mock server; never performs
//! live requests, real logins, or credential access.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::json;

use fragment_api::auth::{
    authenticate_ton_proof, build_telegram_oauth_url, build_ton_proof_message, extract_qr_token,
    extract_tg_auth_result, extract_ton_proof_challenge, normalize_mnemonic_type,
    normalize_wallet_version, parse_telegram_login_status, InMemorySessionStorage, MnemonicType,
    SessionCookies, SessionStorage, TelegramLoginStatus, TonConnectAccount, TonProof,
    TonProofDomain, TonProofSigner, AUTH_REQUIRED_COOKIE_KEYS, MAINNET_CHAIN, REQUIRED_COOKIE_KEYS,
    REQUIRED_COOKIE_KEYS_WALLET,
};
use fragment_api::transport::{
    build_api_headers, classify_api_error, embedded_object, extract_api_hash, inspect_api_error,
    parse_json_object, parse_page_response, unescape_html_entities, validate_page_url,
    validate_proxy_url, validate_redirect_location, validate_relative_path, ApiErrorKind,
    FragmentTransport, TransportConfig, FRAGMENT_BASE_URL, FRAGMENT_DOMAIN,
};
use fragment_api::{Error, Transport};

#[derive(Debug, Clone)]
struct RecordedRequest {
    method: String,
    target: String,
    headers: BTreeMap<String, String>,
    body: String,
}

#[derive(Clone)]
struct MockResponse {
    status: u16,
    reason: &'static str,
    headers: Vec<(&'static str, String)>,
    body: String,
}

impl MockResponse {
    fn ok_html(body: impl Into<String>) -> Self {
        Self {
            status: 200,
            reason: "OK",
            headers: vec![("Content-Type", "text/html; charset=utf-8".to_string())],
            body: body.into(),
        }
    }

    fn ok_json(body: impl Into<String>) -> Self {
        Self {
            status: 200,
            reason: "OK",
            headers: vec![("Content-Type", "application/json".to_string())],
            body: body.into(),
        }
    }

    fn redirect(status: u16, location: impl Into<String>) -> Self {
        Self {
            status,
            reason: "Redirect",
            headers: vec![("Location", location.into())],
            body: String::new(),
        }
    }

    fn status(status: u16, reason: &'static str, body: impl Into<String>) -> Self {
        Self {
            status,
            reason,
            headers: vec![("Content-Type", "text/plain".to_string())],
            body: body.into(),
        }
    }

    fn with_header(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }
}

struct MockServer {
    addr: std::net::SocketAddr,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
    handle: Option<thread::JoinHandle<()>>,
}

impl MockServer {
    fn spawn(responses: Vec<MockResponse>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
        let addr = listener.local_addr().expect("local addr");
        let requests = Arc::new(Mutex::new(Vec::new()));
        let reqs_clone = Arc::clone(&requests);

        let handle = thread::spawn(move || {
            for resp in responses {
                let (mut stream, _) = listener.accept().expect("accept");
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .expect("set timeout");
                let recorded = read_http_request(&mut stream);
                reqs_clone.lock().expect("lock").push(recorded);

                let mut head = format!(
                    "HTTP/1.1 {} {}\r\nContent-Length: {}\r\nConnection: close\r\n",
                    resp.status,
                    resp.reason,
                    resp.body.len()
                );
                for (name, value) in resp.headers {
                    head.push_str(&format!("{name}: {value}\r\n"));
                }
                head.push_str("\r\n");
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(resp.body.as_bytes());
                let _ = stream.flush();
            }
        });

        Self {
            addr,
            requests,
            handle: Some(handle),
        }
    }

    fn requests(&self) -> Vec<RecordedRequest> {
        self.requests.lock().expect("lock").clone()
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn read_http_request(stream: &mut std::net::TcpStream) -> RecordedRequest {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        let n = stream.read(&mut chunk).expect("read");
        if n == 0 {
            panic!("unexpected EOF while reading headers");
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
    };

    let head_str = String::from_utf8_lossy(&buf[..header_end]).into_owned();
    let mut lines = head_str.split("\r\n");
    let req_line = lines.next().expect("request line");
    let mut parts = req_line.split_whitespace();
    let method = parts.next().expect("method").to_string();
    let target = parts.next().expect("target").to_string();

    let mut headers = BTreeMap::new();
    let mut content_length = 0usize;
    for line in lines {
        if line.is_empty() {
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim().to_string();
            if key == "content-length" {
                content_length = val.parse().unwrap_or(0);
            }
            headers.insert(key, val);
        }
    }

    while buf.len() - header_end < content_length {
        let n = stream.read(&mut chunk).expect("read body");
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    let body = String::from_utf8_lossy(&buf[header_end..header_end + content_length]).into_owned();
    RecordedRequest {
        method,
        target,
        headers,
        body,
    }
}

fn synthetic_cookies() -> SessionCookies {
    SessionCookies::from_json(
        r#"{"stel_ssid":"synth_ssid","stel_dt":"-180","stel_token":"synth_tok","stel_ton_token":"synth_ton"}"#,
    )
    .expect("valid synthetic cookies")
}

struct MockProofSigner {
    account: TonConnectAccount,
    domain: String,
    challenge_override: Option<String>,
}

impl MockProofSigner {
    fn new(domain: &str) -> Self {
        Self {
            account: TonConnectAccount {
                address: format!("0:{}", "ab".repeat(32)),
                chain: MAINNET_CHAIN.to_string(),
                public_key: "cd".repeat(32),
                wallet_state_init: "te6ccgEBAQEAAgAAAA==".to_string(),
            },
            domain: domain.to_string(),
            challenge_override: None,
        }
    }
}

impl TonProofSigner for MockProofSigner {
    fn account(&self) -> &TonConnectAccount {
        &self.account
    }

    fn sign_proof(
        &self,
        challenge: &str,
        _domain: &str,
        timestamp: u64,
    ) -> fragment_api::Result<TonProof> {
        Ok(TonProof {
            timestamp,
            domain: TonProofDomain {
                length_bytes: self.domain.len(),
                value: self.domain.clone(),
            },
            payload: self
                .challenge_override
                .clone()
                .unwrap_or_else(|| challenge.to_string()),
            signature: "c3ludGgtc2ln".to_string(),
        })
    }
}

#[test]
fn url_and_relative_path_validation() {
    assert!(validate_page_url("https://fragment.com/").is_ok());
    assert!(validate_page_url("https://fragment.com:443/stars/buy").is_ok());

    for bad in [
        "http://fragment.com/",
        "https://www.fragment.com/",
        "https://evil.fragment.com/",
        "https://fragment.com.evil.com/",
        "https://fragment.com:8443/",
        "https://user:pass@fragment.com/",
        "https://fragment.com/\r\nX-Injected: 1",
        "https://fragment.com/\\evil",
        "",
    ] {
        assert_eq!(
            validate_page_url(bad),
            Err(Error::Invalid),
            "expected invalid: {bad}"
        );
    }

    assert!(validate_relative_path("/").is_ok());
    assert!(validate_relative_path("/stars/buy?sort=desc").is_ok());
    for bad in [
        "",
        "stars/buy",
        "//evil.com/path",
        "/\\evil.com",
        "https://fragment.com/",
        "https://evil.com/",
        "/bad\r\npath",
    ] {
        assert_eq!(
            validate_relative_path(bad),
            Err(Error::Invalid),
            "expected invalid path: {bad}"
        );
    }
}

#[test]
fn redirect_validation_rejects_cross_origin_and_downgrade() {
    assert!(validate_redirect_location("/stars/buy").is_ok());
    assert!(validate_redirect_location("https://fragment.com/gifts").is_ok());
    for bad in [
        "https://evil.example/phish",
        "http://fragment.com/stars",
        "//evil.example/x",
        "https://fragment.com:8443/stars",
        "https://user@fragment.com/stars",
        "/\\evil.example",
    ] {
        assert_eq!(
            validate_redirect_location(bad),
            Err(Error::Mismatch),
            "bad: {bad}"
        );
    }
}

#[test]
fn proxy_validation_redacts_credentials() {
    let info = validate_proxy_url("http://alice:super-secret@127.0.0.1:8080").expect("valid");
    assert_eq!(info.scheme(), "http");
    assert_eq!(info.host(), "127.0.0.1");
    assert_eq!(info.port(), 8080);
    assert!(info.has_credentials());
    let debug = format!("{info:?}");
    assert!(!debug.contains("super-secret"));
    assert!(!debug.contains("alice"));
    assert!(debug.contains("REDACTED"));

    assert!(validate_proxy_url("https://proxy.example:443").is_ok());
    assert!(validate_proxy_url("socks5h://127.0.0.1:9050").is_ok());

    for bad in [
        "ftp://127.0.0.1:21",
        "http://proxy.example",
        "http://127.0.0.1:0",
        "not-a-url",
        "",
    ] {
        assert_eq!(
            validate_proxy_url(bad),
            Err(Error::Invalid),
            "bad proxy: {bad}"
        );
    }

    // Production client rejects SOCKS because Cargo.toml omits the `socks` feature.
    let err = FragmentTransport::new(TransportConfig {
        proxy: Some(validate_proxy_url("socks5://127.0.0.1:9050").expect("syntax ok")),
        ..TransportConfig::default()
    });
    assert_eq!(err.unwrap_err(), Error::Invalid);
}

#[test]
fn cookie_parsing_validation_scoping_and_redaction() {
    let from_hdr = SessionCookies::parse("stel_ssid=s1; stel_dt=-180; stel_token=t1").expect("hdr");
    assert!(from_hdr.validate_account().is_ok());
    assert_eq!(from_hdr.validate_wallet(), Err(Error::Unauthorized));

    let dbg = format!("{from_hdr:?}");
    assert!(!dbg.contains("s1"));
    assert!(!dbg.contains("t1"));
    assert!(dbg.contains("REDACTED"));
    assert!(dbg.contains("stel_ssid"));

    assert!(SessionCookies::from_json(r#"{"stel_ssid":123}"#).is_err());
    assert!(SessionCookies::from_json(r#"["a"]"#).is_err());
    assert!(SessionCookies::from_header("ok=1\r\nbad=2").is_err());

    let mut jar = SessionCookies::new();
    assert_eq!(
        jar.apply_set_cookie("stel_ton_token=abc; Domain=.fragment.com; Secure; HttpOnly"),
        Ok(true)
    );
    assert_eq!(jar.get("stel_ton_token"), Some("abc"));

    // Cross-domain and subdomain cookies must be rejected/ignored.
    assert_eq!(jar.apply_set_cookie("evil=1; Domain=evil.com"), Ok(false));
    assert_eq!(
        jar.apply_set_cookie("sub=1; Domain=sub.fragment.com"),
        Ok(false)
    );
    assert!(jar.get("evil").is_none());
    assert!(jar.get("sub").is_none());

    // Max-Age=0 deletes an existing cookie.
    assert_eq!(
        jar.apply_set_cookie("stel_ton_token=gone; Domain=fragment.com; Max-Age=0"),
        Ok(true)
    );
    assert!(jar.get("stel_ton_token").is_none());

    let store = InMemorySessionStorage::new();
    let cookies = synthetic_cookies();
    store.save("user-1", &cookies).expect("save");
    assert!(store.exists("user-1").expect("exists"));
    assert!(!format!("{store:?}").contains("synth_tok"));
    assert_eq!(store.load("user-1").expect("load"), Some(cookies));
    store.delete("user-1").expect("delete");
    assert!(!store.exists("user-1").expect("exists"));
}

#[test]
fn api_hash_embedded_object_and_html_entity_parsing() {
    assert_eq!(
        extract_api_hash(r#"<script>ajInit({"apiUrl":"\/api?hash=DeAdBeEf01"});</script>"#),
        Ok("DeAdBeEf01".to_string())
    );
    assert_eq!(
        extract_api_hash(r#"<a href="/api?hash=not_hex"></a>"#),
        Err(Error::Api)
    );
    assert_eq!(
        embedded_object(
            r#"Wallet.init({"ton_proof":"abc123","nested":{"x":1}});"#,
            "Wallet.init("
        ),
        Ok(json!({"ton_proof": "abc123", "nested": {"x": 1}}))
    );
    assert_eq!(
        extract_ton_proof_challenge(r#"<script>Wallet.init({"ton_proof":"ch-42"});</script>"#),
        Ok("ch-42".to_string())
    );
    assert_eq!(
        unescape_html_entities("You aren&#39;t an owner &amp; need 35&#8239;000 Stars"),
        "You aren't an owner & need 35\u{202f}000 Stars"
    );

    let html_page = r#"<html><script>ajInit({"state":{"tonRate":5.25}});</script></html>"#;
    assert_eq!(
        parse_page_response(200, html_page),
        Ok(json!({"h": html_page, "s": {"tonRate": 5.25}}))
    );
    assert_eq!(parse_json_object(200, "[1,2,3]"), Err(Error::Api));
    assert_eq!(parse_json_object(429, "{}"), Err(Error::RateLimited));
    assert_eq!(parse_json_object(401, "{}"), Err(Error::Unauthorized));
    assert_eq!(parse_json_object(500, "{}"), Err(Error::Transport));
}

#[test]
fn api_error_classification_matches_python_parity() {
    // Generic error with need_verify=true outside initAdsRechargeRequest stays generic Api error.
    let detail = inspect_api_error(
        &json!({"error": "Operation unavailable", "need_verify": true}),
        None,
    )
    .expect("error");
    assert_eq!(detail.kind, ApiErrorKind::Other);
    assert_eq!(detail.error, Error::Api);

    let kyc = inspect_api_error(
        &json!({"need_verify": true}),
        Some("initAdsRechargeRequest"),
    )
    .expect("kyc");
    assert_eq!(kyc.kind, ApiErrorKind::KycRequired);
    assert_eq!(kyc.error, Error::Api);

    let need_ton = inspect_api_error(&json!({"need_ton": true}), Some("initBuyStarsRequest"))
        .expect("need_ton");
    assert_eq!(need_ton.kind, ApiErrorKind::SessionExpired);
    assert_eq!(need_ton.error, Error::Unauthorized);

    let expired = inspect_api_error(
        &json!({"error": "Session expired"}),
        Some("getBuyStarsLink"),
    )
    .expect("expired");
    assert_eq!(expired.kind, ApiErrorKind::InvoiceExpired);
    assert_eq!(expired.error, Error::Expired);

    let linked = inspect_api_error(
        &json!({"error": "This wallet is already linked"}),
        Some("linkWallet"),
    )
    .expect("linked");
    assert_eq!(linked.kind, ApiErrorKind::WalletAlreadyLinked);
    assert_eq!(linked.error, Error::Duplicate);

    let below = inspect_api_error(
        &json!({"error": "You can buy a minimum of 35&#8239;000 Stars"}),
        None,
    )
    .expect("below");
    assert_eq!(
        below.kind,
        ApiErrorKind::BelowMinimum {
            minimum: Some(35000)
        }
    );
    assert_eq!(below.error, Error::Invalid);

    let above = inspect_api_error(&json!({"error": "You can choose up to 5 winners"}), None)
        .expect("above");
    assert_eq!(above.kind, ApiErrorKind::AboveMaximum { maximum: Some(5) });

    let range = inspect_api_error(
        &json!({"error": "Enter amount from 50 to 10,000,000"}),
        None,
    )
    .expect("range");
    assert_eq!(
        range.kind,
        ApiErrorKind::AmountRange {
            minimum: Some(50),
            maximum: Some(10_000_000)
        }
    );

    let unescaped = inspect_api_error(
        &json!({"error": "You aren&#39;t an owner"}),
        Some("getAssetsList"),
    )
    .expect("owner");
    assert_eq!(unescaped.kind, ApiErrorKind::Other);
    assert_eq!(unescaped.message, "You aren't an owner");
    assert_eq!(classify_api_error(&json!({"ok": true}), None), Ok(()));
}

#[test]
fn wallet_version_mnemonic_oauth_and_proof_message_contracts() {
    assert_eq!(normalize_wallet_version("v5r1"), Ok("V5R1"));
    assert_eq!(normalize_wallet_version("Telegram Wallet"), Ok("WalletTg"));
    assert_eq!(normalize_wallet_version("highload_v3"), Ok("HighloadV3R1"));
    assert_eq!(normalize_wallet_version("WalletV3"), Err(Error::Invalid));

    assert_eq!(
        normalize_mnemonic_type(None, "WalletTg"),
        Ok(MnemonicType::Multichain)
    );
    assert_eq!(
        normalize_mnemonic_type(Some("ton"), "WalletTg"),
        Err(Error::Invalid)
    );
    assert_eq!(normalize_mnemonic_type(None, "V5R1"), Ok(MnemonicType::Ton));

    let raw_addr = format!("0:{}", "11".repeat(32));
    let msg = build_ton_proof_message(&raw_addr, FRAGMENT_DOMAIN, 1_700_000_000, "nonce-1")
        .expect("proof message");
    assert!(msg.starts_with(b"ton-proof-item-v2/"));
    assert!(msg.ends_with(b"nonce-1"));
    assert_eq!(
        build_ton_proof_message(&raw_addr, "evil.example", 1_700_000_000, "nonce-1"),
        Err(Error::Invalid)
    );

    let oauth = build_telegram_oauth_url("/auth/auth", &[("quick_auth", "new")]).expect("oauth");
    assert_eq!(oauth.scheme(), "https");
    assert_eq!(oauth.host_str(), Some("oauth.telegram.org"));
    assert_eq!(
        extract_qr_token(r#"<script>setToken('tok-abc');</script>"#),
        Ok("tok-abc".to_string())
    );
    assert_eq!(
        extract_tg_auth_result("location='/#tgAuthResult=eyJ_ok-1';"),
        Ok("eyJ_ok-1".to_string())
    );
    assert_eq!(
        parse_telegram_login_status(&json!({"status": "refresh", "qtoken": "q2"})),
        Ok(TelegramLoginStatus::Refresh {
            qtoken: Some("q2".to_string())
        })
    );
    assert_eq!(
        parse_telegram_login_status(&json!({"status": "confirmed"})),
        Ok(TelegramLoginStatus::Confirmed)
    );
    assert_eq!(REQUIRED_COOKIE_KEYS.len(), 3);
    assert_eq!(REQUIRED_COOKIE_KEYS_WALLET.len(), 4);
    assert_eq!(AUTH_REQUIRED_COOKIE_KEYS.len(), 3);
}

#[test]
fn mock_server_bad_hash_refreshes_once_and_preserves_method_and_headers() {
    let server = MockServer::spawn(vec![
        MockResponse::ok_html(r#"<script>ajInit({"apiUrl":"\/api?hash=aaaa1111"});</script>"#),
        MockResponse::ok_json(r#"{"error":"Bad request"}"#),
        MockResponse::ok_html(r#"<script>ajInit({"apiUrl":"\/api?hash=bbbb2222"});</script>"#),
        MockResponse::ok_json(r#"{"ok":true}"#),
    ]);

    let transport = FragmentTransport::for_loopback_test(
        server.addr,
        TransportConfig {
            cookies: synthetic_cookies(),
            ..TransportConfig::default()
        },
    )
    .expect("loopback transport");

    // Injected "method" field must never override the explicit method argument.
    let result = transport
        .api(
            "/gifts",
            "searchAuctions",
            &[
                ("type", "gifts".to_string()),
                ("method", "tonTerminateSession".to_string()),
            ],
        )
        .expect("api call");
    assert_eq!(result, json!({"ok": true}));

    let reqs = server.requests();
    assert_eq!(reqs.len(), 4);
    assert_eq!(reqs[0].method, "GET");
    assert_eq!(reqs[0].target, "/gifts");
    assert_eq!(reqs[1].method, "POST");
    assert_eq!(reqs[1].target, "/api?hash=aaaa1111");
    assert_eq!(reqs[2].method, "GET");
    assert_eq!(reqs[3].method, "POST");
    assert_eq!(reqs[3].target, "/api?hash=bbbb2222");

    // Verify Fragment origin/referer headers and overridden method protection.
    assert_eq!(
        reqs[1].headers.get("origin").map(String::as_str),
        Some(FRAGMENT_BASE_URL)
    );
    assert_eq!(
        reqs[1].headers.get("referer").map(String::as_str),
        Some("https://fragment.com/gifts")
    );
    assert_eq!(
        reqs[1].headers.get("x-aj-referer").map(String::as_str),
        Some("https://fragment.com/gifts")
    );
    assert!(reqs[1].body.contains("method=searchAuctions"));
    assert!(!reqs[1].body.contains("tonTerminateSession"));
    assert!(reqs[1]
        .headers
        .get("cookie")
        .is_some_and(|c| c.contains("stel_ssid=synth_ssid")));

    // `Debug` on transport must redact cookie values.
    assert!(!format!("{transport:?}").contains("synth_tok"));
    // Header builder also validates page URL.
    assert!(build_api_headers("https://evil.example/x", None).is_err());
}

#[test]
fn mock_server_rejects_redirects_and_stops_after_second_bad_request() {
    let server = MockServer::spawn(vec![
        MockResponse::redirect(302, "https://evil.example/login"),
        MockResponse::redirect(302, "/login"),
        MockResponse::status(429, "Too Many Requests", "slow down"),
        MockResponse::ok_html(r#"<a href="/api?hash=1111"></a>"#),
        MockResponse::ok_json(r#"{"error":"Bad request"}"#),
        MockResponse::ok_html(r#"<a href="/api?hash=2222"></a>"#),
        MockResponse::ok_json(r#"{"error":"Bad request"}"#),
    ]);

    let transport = FragmentTransport::for_loopback_test(server.addr, TransportConfig::default())
        .expect("loopback transport");

    assert_eq!(transport.get("/my/profile"), Err(Error::Mismatch));
    assert_eq!(transport.get("/my/profile"), Err(Error::Transport));
    assert_eq!(transport.get("/stars"), Err(Error::RateLimited));
    assert_eq!(
        transport.api("/", "searchAuctions", &[]),
        Ok(json!({"error": "Bad request"}))
    );
    assert_eq!(server.requests().len(), 7);
}

#[test]
fn mock_server_ton_proof_auth_scopes_cookies_and_rejects_wrong_domain() {
    let server = MockServer::spawn(vec![
        MockResponse::ok_html(
            r#"<script>Wallet.init({"ton_proof":"proof-challenge-1"});</script>"#,
        ),
        MockResponse::ok_html(r#"<a href="/api?hash=cafe0123"></a>"#),
        MockResponse::ok_json(r#"{"ok":true}"#)
            .with_header(
                "Set-Cookie",
                "stel_ssid=new_ssid; Domain=.fragment.com; Secure; HttpOnly",
            )
            .with_header(
                "Set-Cookie",
                "stel_ton_token=new_ton; Domain=fragment.com; Secure; HttpOnly",
            )
            .with_header("Set-Cookie", "evil_cookie=nope; Domain=evil.example"),
    ]);

    let transport = FragmentTransport::for_loopback_test(server.addr, TransportConfig::default())
        .expect("loopback transport");

    let signer = MockProofSigner::new(FRAGMENT_DOMAIN);
    let cookies = authenticate_ton_proof(&transport, &signer, 1_700_000_001).expect("auth ok");
    assert!(cookies.validate_auth().is_ok());
    assert_eq!(cookies.get("stel_ssid"), Some("new_ssid"));
    assert_eq!(cookies.get("stel_ton_token"), Some("new_ton"));
    assert_eq!(cookies.get("stel_dt"), Some("-180"));
    assert!(cookies.get("evil_cookie").is_none());

    // Wrong domain proof is rejected before calling checkTonProofAuth.
    let reject_server = MockServer::spawn(vec![MockResponse::ok_html(
        r#"<script>Wallet.init({"ton_proof":"proof-challenge-2"});</script>"#,
    )]);
    let reject_transport =
        FragmentTransport::for_loopback_test(reject_server.addr, TransportConfig::default())
            .expect("loopback transport");
    let bad_signer = MockProofSigner::new("phish.example");
    assert_eq!(
        authenticate_ton_proof(&reject_transport, &bad_signer, 1_700_000_002),
        Err(Error::Mismatch)
    );
    assert_eq!(reject_server.requests().len(), 1);
}

#[test]
fn loopback_constructor_refuses_non_loopback_ip() {
    let remote: std::net::SocketAddr = "93.184.216.34:80".parse().expect("ip");
    assert_eq!(
        FragmentTransport::for_loopback_test(remote, TransportConfig::default()).unwrap_err(),
        Error::Invalid
    );
}

#[test]
fn mock_server_page_normalizes_html_and_omits_content_type() {
    let server = MockServer::spawn(vec![
        MockResponse::ok_html(
            r#"<html><script>ajInit({"state":{"tonRate":6.5}});</script></html>"#,
        ),
        MockResponse::ok_json(r#"{"h":"<div>ok</div>","s":{"page":2}}"#),
    ]);

    let transport = FragmentTransport::for_loopback_test(
        server.addr,
        TransportConfig {
            cookies: synthetic_cookies(),
            ..TransportConfig::default()
        },
    )
    .expect("loopback transport");

    let html_res = transport.page("/stars/buy").expect("html page");
    assert_eq!(html_res["s"], json!({"tonRate": 6.5}));
    let json_res = transport.page("/stars/buy?offset=2").expect("json page");
    assert_eq!(json_res, json!({"h": "<div>ok</div>", "s": {"page": 2}}));

    let reqs = server.requests();
    assert_eq!(reqs.len(), 2);
    assert!(!reqs[0].headers.contains_key("content-type"));
    assert_eq!(
        reqs[0].headers.get("referer").map(String::as_str),
        Some("https://fragment.com/stars/buy")
    );
    assert_eq!(
        reqs[0].headers.get("x-requested-with").map(String::as_str),
        Some("XMLHttpRequest")
    );
}

#[test]
fn mock_server_post_network_error_is_not_retried_and_forget_invalidates_hash() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let addr = listener.local_addr().expect("addr");
    let seen = Arc::new(Mutex::new(0usize));
    let seen_clone = Arc::clone(&seen);

    let handle = thread::spawn(move || {
        // First request: serve page with hash.
        let (mut s1, _) = listener.accept().expect("accept 1");
        let _ = read_http_request(&mut s1);
        *seen_clone.lock().expect("lock") += 1;
        let body = r#"<a href="/api?hash=dead0001"></a>"#;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = s1.write_all(resp.as_bytes());
        let _ = s1.flush();

        // Second request (POST): abruptly close connection to simulate network failure.
        let (s2, _) = listener.accept().expect("accept 2");
        *seen_clone.lock().expect("lock") += 1;
        drop(s2);
    });

    let transport = FragmentTransport::for_loopback_test(
        addr,
        TransportConfig {
            cookies: synthetic_cookies(),
            ..TransportConfig::default()
        },
    )
    .expect("loopback transport");

    assert_eq!(
        transport.api("/stars", "initBuyStarsRequest", &[]),
        Err(Error::Transport)
    );
    handle.join().expect("join");
    assert_eq!(*seen.lock().expect("lock"), 2);

    // Clearing cookies removes credentials and drops cached hashes.
    transport
        .forget_cookies(&["stel_ton_token"])
        .expect("forget");
    let cookies = transport.cookies().expect("cookies");
    assert!(!cookies.has_ton_token());
    assert!(cookies.get("stel_token").is_some());
}
