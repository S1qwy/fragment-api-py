use crate::{Error, Result};
use serde_json::Value;

#[derive(Clone, PartialEq, Eq)]
pub struct Message {
    pub address: String,
    pub amount: u64,
    pub payload: Option<String>,
    pub state_init: Option<String>,
}

pub struct Expected {
    pub sender: String,
    pub principal: u64,
    pub messages: Vec<Message>,
    pub balance: u64,
    pub gas_reserve: u64,
    pub max_messages: usize,
}

pub struct Review {
    id: String,
    sender: String,
    expires: u64,
    messages: Vec<Message>,
    total: u64,
    principal: u64,
}

pub(crate) fn units(value: &Value) -> Result<u64> {
    value
        .as_u64()
        .or_else(|| {
            value
                .as_str()
                .filter(|s| s.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|s| s.parse().ok())
        })
        .ok_or(Error::Invalid)
}

impl Review {
    pub fn id(&self) -> &str {
        &self.id
    }
    pub fn sender(&self) -> &str {
        &self.sender
    }
    pub fn messages(&self) -> &[Message] {
        &self.messages
    }
    pub fn expires(&self) -> u64 {
        self.expires
    }
    pub fn total(&self) -> u64 {
        self.total
    }
    pub fn principal(&self) -> u64 {
        self.principal
    }

    pub fn verify(id: &str, invoice: &Value, expected: Expected, now: u64) -> Result<Self> {
        let tx = &invoice["transaction"];
        if invoice.get("req_id").is_some_and(|v| v != id) {
            return Err(Error::Mismatch);
        }
        if id.trim().is_empty() || expected.sender.trim().is_empty() || invoice.get("evm").is_some()
        {
            return Err(Error::Invalid);
        }
        for key in ["from", "sender"] {
            if tx
                .get(key)
                .is_some_and(|v| v.as_str() != Some(&expected.sender))
            {
                return Err(Error::Mismatch);
            }
        }
        let expires = units(tx.get("validUntil").unwrap_or(&tx["valid_until"]))?;
        if expires <= now {
            return Err(Error::Expired);
        }
        let raw = tx["messages"].as_array().ok_or(Error::Invalid)?;
        if raw.is_empty()
            || raw.len() > expected.max_messages
            || raw.len() != expected.messages.len()
        {
            return Err(Error::Mismatch);
        }
        let mut total = 0u64;
        for (v, m) in raw.iter().zip(&expected.messages) {
            let obj = v.as_object().ok_or(Error::Invalid)?;
            if obj
                .keys()
                .any(|k| !matches!(k.as_str(), "address" | "amount" | "payload" | "stateInit"))
                || m.address.trim().is_empty()
                || m.amount == 0
                || v["address"] != m.address
                || units(&v["amount"])? != m.amount
                || v["payload"] != serde_json::json!(m.payload)
                || v["stateInit"] != serde_json::json!(m.state_init)
            {
                return Err(Error::Mismatch);
            }
            total = total.checked_add(m.amount).ok_or(Error::Invalid)?;
        }
        if total < expected.principal
            || total
                .checked_add(expected.gas_reserve)
                .ok_or(Error::Invalid)?
                > expected.balance
        {
            return Err(Error::Mismatch);
        }
        Ok(Self {
            id: id.into(),
            sender: expected.sender,
            expires,
            messages: expected.messages,
            total,
            principal: expected.principal,
        })
    }

    /// Reserve durably before calling the signer. Ambiguous failures stay reserved.
    pub fn approve(
        self,
        now: u64,
        store: &dyn Reservations,
        signer: &dyn ExternalSigner,
    ) -> Result<Vec<u8>> {
        if now >= self.expires {
            return Err(Error::Expired);
        }
        if signer.address() != self.sender {
            return Err(Error::Mismatch);
        }
        store.claim(&self.id)?;
        signer.sign(&self)
    }
}
pub trait Reservations {
    /// Atomically reject any previously claimed request ID, including across restarts.
    fn claim(&self, id: &str) -> Result<()>;
}
pub trait ExternalSigner {
    fn address(&self) -> &str;
    fn sign(&self, review: &Review) -> Result<Vec<u8>>;
}

pub struct Batch {
    items: Vec<Review>,
    total: u64,
    expires: u64,
}
impl Batch {
    pub fn new(
        items: Vec<Review>,
        capacity: usize,
        balance: u64,
        reserve: u64,
        now: u64,
    ) -> Result<Self> {
        let first = items.first().ok_or(Error::Invalid)?;
        let mut ids = std::collections::HashSet::new();
        let mut total = 0u64;
        let mut count = 0usize;
        let mut expires = first.expires;
        for item in &items {
            if item.sender != first.sender {
                return Err(Error::Mismatch);
            }
            if !ids.insert(item.id()) {
                return Err(Error::Duplicate);
            }
            count = count
                .checked_add(item.messages.len())
                .ok_or(Error::Invalid)?;
            total = total.checked_add(item.total).ok_or(Error::Invalid)?;
            expires = expires.min(item.expires);
        }
        if expires <= now {
            return Err(Error::Expired);
        }
        if count > capacity || total.checked_add(reserve).ok_or(Error::Invalid)? > balance {
            return Err(Error::Invalid);
        }
        Ok(Self {
            items,
            total,
            expires,
        })
    }
    pub fn items(&self) -> &[Review] {
        &self.items
    }
    pub fn total(&self) -> u64 {
        self.total
    }
    pub fn expires(&self) -> u64 {
        self.expires
    }
    pub fn approve(
        self,
        now: u64,
        store: &dyn Reservations,
        signer: &dyn BatchSigner,
    ) -> Result<Vec<u8>> {
        if now >= self.expires {
            return Err(Error::Expired);
        }
        if signer.address() != self.items[0].sender {
            return Err(Error::Mismatch);
        }
        // A partial reservation failure intentionally blocks signing and retains prior claims.
        for item in &self.items {
            store.claim(item.id())?;
        }
        signer.sign_batch(&self)
    }
}
pub trait BatchSigner {
    fn address(&self) -> &str;
    fn sign_batch(&self, batch: &Batch) -> Result<Vec<u8>>;
}

/// Caller-supplied standard TON provider. All balances are integer base units.
pub trait TonProvider {
    fn wallet(&self, address: &str) -> Result<WalletState>;
}
pub struct WalletState {
    pub address: String,
    pub nanoton: u64,
    pub usdt_units: u64,
}
pub fn get_wallet(provider: &dyn TonProvider, address: &str) -> Result<WalletState> {
    if address.trim().is_empty() {
        return Err(Error::Invalid);
    }
    let state = provider.wallet(address)?;
    if state.address != address {
        return Err(Error::Mismatch);
    }
    Ok(state)
}
