use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Unauthorized,
    Transport,
    RateLimited,
    Api,
    Expired,
    Duplicate,
    Mismatch,
}

pub type Result<T> = std::result::Result<T, Error>;

/// Paths are relative to the fixed Fragment origin. API fields are form encoded.
pub trait Transport {
    /// Remove local session material after a server-confirmed logout.
    fn forget_session(&self, _wallet_only: bool) -> Result<()> {
        Err(Error::Invalid)
    }
    fn get(&self, path: &str) -> Result<String>;
    fn api(&self, page: &str, method: &str, fields: &[(&str, String)]) -> Result<Value>;
}
pub mod auth;
pub mod catalog;
pub mod chain;
pub mod client;
pub mod journal;
pub mod models;
pub mod purchases;
pub mod session;
pub mod transport;
pub mod wallet;
