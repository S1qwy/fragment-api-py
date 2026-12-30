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
    fn get(&self, path: &str) -> Result<String>;
    fn api(&self, page: &str, method: &str, fields: &[(&str, String)]) -> Result<Value>;
}
