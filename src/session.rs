use crate::{auth::*, transport::FragmentTransport, Error, Result, Transport};
use reqwest::blocking::Client;
use serde_json::Value;
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

fn key(id: &str) -> Result<String> {
    if id.is_empty()
        || id.len() > 100
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
    {
        return Err(Error::Invalid);
    }
    Ok(format!("session-{id}"))
}
fn io<T>(_: T) -> Error {
    Error::Transport
}
pub struct FileSessions(PathBuf);
impl FileSessions {
    pub fn open(path: &Path) -> Result<Self> {
        if !path.is_dir() {
            return Err(Error::Invalid);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if path.metadata().map_err(io)?.permissions().mode() & 0o077 != 0 {
                return Err(Error::Unauthorized);
            }
        }
        Ok(Self(path.canonicalize().map_err(io)?))
    }
    fn path(&self, id: &str) -> Result<PathBuf> {
        Ok(self.0.join(key(id)?))
    }
}
impl SessionStorage for FileSessions {
    fn save(&self, id: &str, c: &SessionCookies) -> Result<()> {
        let path = self.path(id)?;
        let mut f = tempfile::NamedTempFile::new_in(&self.0).map_err(io)?;
        f.write_all(c.to_header_value().as_bytes()).map_err(io)?;
        f.as_file().sync_all().map_err(io)?;
        f.persist(path).map_err(io)?;
        Ok(())
    }
    fn load(&self, id: &str) -> Result<Option<SessionCookies>> {
        let path = self.path(id)?;
        if !path.try_exists().map_err(io)? {
            return Ok(None);
        }
        if !path.symlink_metadata().map_err(io)?.is_file() {
            return Err(Error::Invalid);
        }
        let raw = std::fs::read_to_string(path).map_err(io)?;
        Ok(Some(SessionCookies::from_header(&raw)?))
    }
    fn delete(&self, id: &str) -> Result<()> {
        match std::fs::remove_file(self.path(id)?) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            _ => Err(Error::Transport),
        }
    }
}
pub struct RedisSessions {
    client: redis::Client,
    ttl: u32,
}
impl RedisSessions {
    pub fn new(url: &str, ttl: u32) -> Result<Self> {
        if !url.starts_with("rediss://") || url.contains('#') || ttl == 0 {
            return Err(Error::Invalid);
        }
        Ok(Self {
            client: redis::Client::open(url).map_err(io)?,
            ttl,
        })
    }
    fn command<T: redis::FromRedisValue>(&self, cmd: &redis::Cmd) -> Result<T> {
        let timeout = Duration::from_secs(10);
        let mut c = self
            .client
            .get_connection_with_timeout(timeout)
            .map_err(io)?;
        c.set_read_timeout(Some(timeout)).map_err(io)?;
        c.set_write_timeout(Some(timeout)).map_err(io)?;
        cmd.query(&mut c).map_err(io)
    }
}
impl SessionStorage for RedisSessions {
    fn save(&self, id: &str, c: &SessionCookies) -> Result<()> {
        self.command(
            redis::cmd("SETEX")
                .arg(key(id)?)
                .arg(self.ttl)
                .arg(c.to_header_value()),
        )
    }
    fn load(&self, id: &str) -> Result<Option<SessionCookies>> {
        let v: Option<String> = self.command(redis::cmd("GET").arg(key(id)?))?;
        v.as_deref().map(SessionCookies::from_header).transpose()
    }
    fn delete(&self, id: &str) -> Result<()> {
        let _: i64 = self.command(redis::cmd("DEL").arg(key(id)?))?;
        Ok(())
    }
}

/// Each login owns a new Telegram-only HTTP cookie jar.
pub struct TelegramOAuth {
    http: Client,
    deadline: Instant,
}
impl TelegramOAuth {
    pub fn new(timeout: Duration) -> Result<Self> {
        if timeout.is_zero() || timeout > Duration::from_secs(600) {
            return Err(Error::Invalid);
        }
        let http = Client::builder()
            .https_only(true)
            .no_proxy()
            .cookie_store(true)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(io)?;
        Ok(Self {
            http,
            deadline: Instant::now() + timeout,
        })
    }
    fn request(&self, path: &str, params: &[(&str, &str)], post: bool) -> Result<String> {
        let url = build_telegram_oauth_url(path, params)?;
        let remaining = self
            .deadline
            .checked_duration_since(Instant::now())
            .ok_or(Error::Expired)?;
        let request = if post {
            self.http.post(url).body("")
        } else {
            self.http.get(url)
        };
        let response = request
            .timeout(remaining.min(Duration::from_secs(20)))
            .send()
            .map_err(io)?;
        if response.status().as_u16() == 429 {
            return Err(Error::RateLimited);
        }
        if !response.status().is_success() {
            return Err(Error::Unauthorized);
        }
        let mut body = String::new();
        response
            .take(2_000_001)
            .read_to_string(&mut body)
            .map_err(io)?;
        if body.len() > 2_000_000 {
            return Err(Error::Invalid);
        }
        Ok(body)
    }
    /// The callback displays the official URL and can cancel by returning an error.
    pub fn login(
        self,
        fragment: &FragmentTransport,
        mut display: impl FnMut(&str) -> Result<()>,
    ) -> Result<SessionCookies> {
        fragment.cookies()?.validate_auth()?;
        let mut token =
            extract_qr_token(&self.request("/auth/auth", &[("quick_auth", "new")], false)?)?;
        let show = |token: &str| -> Result<String> {
            if token.is_empty()
                || !token
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"_-".contains(&c))
            {
                return Err(Error::Invalid);
            }
            Ok(format!("https://t.me/oauth?startapp={token}"))
        };
        display(&show(&token)?)?;
        loop {
            let raw = self.request("/auth/login", &[("qtoken", &token)], true)?;
            let v: Value = serde_json::from_str(&raw).map_err(io)?;
            match parse_telegram_login_status(&v)? {
                TelegramLoginStatus::Refresh { qtoken } => {
                    if let Some(next) = qtoken {
                        token = next;
                    }
                    display(&show(&token)?)?;
                }
                TelegramLoginStatus::Confirmed => {
                    let auth = extract_tg_auth_result(&self.request("/auth/push", &[], false)?)?;
                    let result = fragment.api("/", "logIn", &[("auth", auth)])?;
                    crate::transport::classify_api_error(&result, Some("logIn"))?;
                    let cookies = fragment.cookies()?;
                    cookies.validate_wallet()?;
                    return Ok(cookies);
                }
                TelegramLoginStatus::Consumed => {}
                TelegramLoginStatus::Expired => return Err(Error::Expired),
                _ => return Err(Error::Unauthorized),
            }
            std::thread::sleep(
                Duration::from_secs(1).min(self.deadline.saturating_duration_since(Instant::now())),
            );
        }
    }
}

/// Establish a new user-owned session. The calling UI must display the
/// authorization link privately and the user must confirm via Telegram.
pub fn authenticate(
    signer: &dyn TonProofSigner,
    timeout: Duration,
    display: impl FnMut(&str) -> Result<()>,
) -> Result<FragmentTransport> {
    let fragment = FragmentTransport::new(Default::default())?;
    let now = std::time::UNIX_EPOCH.elapsed().map_err(io)?.as_secs();
    let cookies = authenticate_ton_proof(&fragment, signer, now)?;
    if cookies.validate_wallet().is_err() {
        TelegramOAuth::new(timeout)?.login(&fragment, display)?;
    }
    Ok(fragment)
}
