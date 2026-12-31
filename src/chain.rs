//! Read-only TON Center mainnet adapter. Never forwards Fragment cookies.
use crate::{
    purchases::JettonVerifier,
    wallet::{units, Review, TonProvider, WalletState},
    Error, Result,
};
use serde_json::Value;
use std::{io::Read, time::Duration};
use tonlib_core::{
    cell::BagOfCells,
    message::{JettonTransferMessage, TonMessage},
    TonAddress,
};
pub const USDT_MASTER: &str = "EQCxE6mUtQJKFnGfaROTKOt1lZbDiiX1kCixRv7Nw2Id_sDs";
fn address(raw: &str) -> Result<TonAddress> {
    raw.parse().map_err(|_| Error::Invalid)
}
fn addr(v: &Value) -> Result<TonAddress> {
    address(v.as_str().ok_or(Error::Api)?)
}
pub struct TonCenter(reqwest::blocking::Client);
impl TonCenter {
    pub fn new() -> Result<Self> {
        Ok(Self(
            reqwest::blocking::Client::builder()
                .no_proxy()
                .https_only(true)
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(15))
                .build()
                .map_err(|_| Error::Transport)?,
        ))
    }
    fn fetch(&self, path: &str, q: &[(&str, &str)]) -> Result<Value> {
        let r = self
            .0
            .get(format!("https://toncenter.com/api/v3/{path}"))
            .query(q)
            .send()
            .map_err(|_| Error::Transport)?;
        if r.status().as_u16() == 429 {
            return Err(Error::RateLimited);
        }
        if !r.status().is_success() {
            return Err(Error::Transport);
        }
        let mut data = Vec::new();
        r.take(1_000_001)
            .read_to_end(&mut data)
            .map_err(|_| Error::Transport)?;
        if data.len() > 1_000_000 {
            return Err(Error::Invalid);
        }
        serde_json::from_slice(&data).map_err(|_| Error::Api)
    }
    fn jettons(&self, owner: &str) -> Result<Value> {
        address(owner)?;
        self.fetch(
            "jetton/wallets",
            &[("owner_address", owner), ("jetton_address", USDT_MASTER)],
        )
    }
    pub fn verifier(
        &self,
        owner: &str,
        recipient: &str,
        destination: &str,
    ) -> Result<UsdtVerifier> {
        UsdtVerifier::from_response(owner, recipient, destination, &self.jettons(owner)?)
    }
}
fn token(owner: &str, response: &Value) -> Result<Option<(TonAddress, u64)>> {
    let rows = response["jetton_wallets"].as_array().ok_or(Error::Api)?;
    let row = match rows.as_slice() {
        [] => return Ok(None),
        [row] => row,
        _ => return Err(Error::Mismatch),
    };
    if addr(&row["owner"])? != address(owner)? || addr(&row["jetton"])? != address(USDT_MASTER)? {
        return Err(Error::Mismatch);
    }
    Ok(Some((addr(&row["address"])?, units(&row["balance"])?)))
}
pub fn parse_wallet(owner: &str, accounts: &Value, jettons: &Value) -> Result<WalletState> {
    let rows = accounts["accounts"].as_array().ok_or(Error::Api)?;
    if rows.len() != 1 || addr(&rows[0]["address"])? != address(owner)? {
        return Err(Error::Mismatch);
    }
    Ok(WalletState {
        address: owner.into(),
        nanoton: units(&rows[0]["balance"])?,
        usdt_units: token(owner, jettons)?.map_or(0, |x| x.1),
    })
}
impl TonProvider for TonCenter {
    fn wallet(&self, owner: &str) -> Result<WalletState> {
        address(owner)?;
        parse_wallet(
            owner,
            &self.fetch("accountStates", &[("address", owner)])?,
            &self.jettons(owner)?,
        )
    }
}
pub struct UsdtVerifier {
    owner: TonAddress,
    token_wallet: TonAddress,
    recipient: String,
    destination: TonAddress,
}
impl UsdtVerifier {
    /// Only use trusted provider responses. Destination must be verified independently.
    pub fn from_response(
        owner: &str,
        recipient: &str,
        destination: &str,
        response: &Value,
    ) -> Result<Self> {
        if recipient.trim().is_empty() {
            return Err(Error::Invalid);
        }
        Ok(Self {
            owner: address(owner)?,
            token_wallet: token(owner, response)?.ok_or(Error::Mismatch)?.0,
            recipient: recipient.into(),
            destination: address(destination)?,
        })
    }
}
impl JettonVerifier for UsdtVerifier {
    fn verify_usdt(&self, review: &Review, recipient: &str, amount: u64) -> Result<()> {
        if amount == 0 || recipient != self.recipient || address(review.sender())? != self.owner {
            return Err(Error::Mismatch);
        }
        let mut found = false;
        for m in review.messages() {
            if address(&m.address)? != self.token_wallet {
                continue;
            }
            if found || m.state_init.is_some() {
                return Err(Error::Mismatch);
            }
            let payload = m
                .payload
                .as_deref()
                .filter(|p| p.len() <= 65536)
                .ok_or(Error::Invalid)?;
            let root = BagOfCells::parse_base64(payload)
                .and_then(|b| b.single_root())
                .map_err(|_| Error::Invalid)?;
            let transfer = JettonTransferMessage::parse(&root).map_err(|_| Error::Invalid)?;
            if transfer.amount != amount.into()
                || transfer.destination != self.destination
                || transfer.response_destination != self.owner
            {
                return Err(Error::Mismatch);
            }
            found = true;
        }
        if !found {
            return Err(Error::Mismatch);
        }
        Ok(())
    }
}
