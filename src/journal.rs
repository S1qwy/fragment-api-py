//! Local append-only claims. Use a private, trusted directory on a local filesystem.
use crate::{client::Client, wallet::Reservations, Error, Result};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub enum Outcome {
    Settled,
    NotBroadcast,
}
#[derive(Serialize, Deserialize)]
pub struct Resolution {
    pub outcome: Outcome,
    pub evidence: String,
}
pub struct Record {
    pub id: String,
    pub resolution: Option<Resolution>,
    pub confirmed: bool,
}
pub struct Journal(PathBuf);
fn io(_: std::io::Error) -> Error {
    Error::Transport
}
fn write_once(path: &Path, data: &[u8]) -> Result<()> {
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            Error::Duplicate
        } else {
            io(e)
        }
    })?;
    f.write_all(data).map_err(io)?;
    f.sync_all().map_err(io)?;
    #[cfg(unix)]
    fs::File::open(path.parent().ok_or(Error::Invalid)?)
        .and_then(|d| d.sync_all())
        .map_err(io)?;
    Ok(())
}
impl Journal {
    pub fn open(dir: &Path) -> Result<Self> {
        if !dir.is_dir() {
            return Err(Error::Invalid);
        }
        Ok(Self(dir.canonicalize().map_err(io)?))
    }
    fn path(&self, id: &str, ext: &str) -> Result<PathBuf> {
        if id.trim().is_empty() || id.len() > 110 {
            return Err(Error::Invalid);
        }
        let key = id
            .as_bytes()
            .iter()
            .map(|v| format!("{v:02x}"))
            .collect::<String>();
        Ok(self.0.join(key).with_extension(ext))
    }
    pub fn get_payment(&self, id: &str) -> Result<Option<Record>> {
        let path = self.path(id, "claim")?;
        if !path.try_exists().map_err(io)? {
            return Ok(None);
        }
        if fs::read_to_string(path).map_err(io)? != id {
            return Err(Error::Mismatch);
        }
        let result = self.path(id, "resolution")?;
        let resolution = if result.try_exists().map_err(io)? {
            Some(
                serde_json::from_slice(&fs::read(result).map_err(io)?)
                    .map_err(|_| Error::Invalid)?,
            )
        } else {
            None
        };
        let confirmed = self.path(id, "confirmed")?;
        let confirmed =
            confirmed.try_exists().map_err(io)? && fs::read_to_string(confirmed).map_err(io)? == id;
        Ok(Some(Record {
            id: id.into(),
            resolution,
            confirmed,
        }))
    }
    pub fn list_payments(&self) -> Result<Vec<Record>> {
        let mut records = Vec::new();
        for entry in fs::read_dir(&self.0).map_err(io)? {
            let path = entry.map_err(io)?.path();
            if path.extension().is_some_and(|s| s == "claim") {
                let id = fs::read_to_string(&path).map_err(io)?;
                if self.path(&id, "claim")? != path {
                    return Err(Error::Mismatch);
                }
                records.push(self.get_payment(&id)?.ok_or(Error::Invalid)?);
            }
        }
        Ok(records)
    }
    /// Evidence is an operator-supplied public reference. It is not verified here.
    pub fn resolve_payment(&mut self, id: &str, outcome: Outcome, evidence: &str) -> Result<()> {
        let _guard = self.lock()?;
        if evidence.trim().is_empty() || self.get_payment(id)?.ok_or(Error::Invalid)?.confirmed {
            return Err(Error::Invalid);
        }
        let data = serde_json::to_vec(&Resolution {
            outcome,
            evidence: evidence.into(),
        })
        .map_err(|_| Error::Invalid)?;
        write_once(&self.path(id, "resolution")?, &data)
    }
    /// One read of the original invoice state, never a resubmission.
    pub fn reconcile_payment(
        &mut self,
        client: &Client<'_>,
        id: &str,
        page: &str,
        state_method: &str,
    ) -> Result<bool> {
        let _guard = self.lock()?;
        let record = self.get_payment(id)?.ok_or(Error::Invalid)?;
        if record.confirmed {
            return Ok(true);
        }
        if record
            .resolution
            .is_some_and(|r| r.outcome == Outcome::NotBroadcast)
        {
            return Ok(false);
        }
        if !matches!(
            state_method,
            "updateStarsBuyState"
                | "updatePremiumState"
                | "updateStarsGiveawayState"
                | "updatePremiumGiveawayState"
                | "updateAdsState"
                | "updateGatewayState"
        ) {
            return Err(Error::Invalid);
        }
        let dh = std::time::UNIX_EPOCH
            .elapsed()
            .map_err(|_| Error::Invalid)?
            .as_nanos();
        let v = client.call(
            page,
            state_method,
            &[
                ("id", id.into()),
                ("mode", "new".into()),
                ("lv", "false".into()),
                ("dh", dh.to_string()),
            ],
        )?;
        if v["mode"] != "done" || v["need_update"] != false {
            return Ok(false);
        }
        if v.get("req_id")
            .or_else(|| v.get("id"))
            .and_then(|v| v.as_str())
            != Some(id)
        {
            return Err(Error::Mismatch);
        }
        write_once(&self.path(id, "confirmed")?, id.as_bytes())?;
        Ok(true)
    }
}
impl Reservations for Journal {
    fn claim(&self, id: &str) -> Result<()> {
        write_once(&self.path(id, "claim")?, id.as_bytes())
    }
}

#[derive(Serialize, Deserialize)]
pub struct SignedPayment {
    pub id: String,
    pub sender: String,
    pub expires: u64,
    boc: String,
}
impl SignedPayment {
    pub fn boc(&self) -> &str {
        &self.boc
    }
}
impl Journal {
    fn lock(&self) -> Result<fs::File> {
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.0.join("journal.lock"))
            .map_err(io)?;
        fs2::FileExt::try_lock_exclusive(&file).map_err(|_| Error::Duplicate)?;
        Ok(file)
    }
    /// The signer returns raw BOC bytes. No broadcast occurs here.
    pub fn approve(
        &self,
        review: crate::wallet::Review,
        now: u64,
        signer: &dyn crate::wallet::ExternalSigner,
    ) -> Result<SignedPayment> {
        use base64::Engine;
        let _guard = self.lock()?;
        let id = review.id().to_owned();
        let sender = review.sender().to_owned();
        let expires = review.expires();
        if signer.address() != sender || expires <= now {
            return Err(if expires <= now {
                Error::Expired
            } else {
                Error::Mismatch
            });
        }
        for record in self.list_payments()? {
            if !record.confirmed && record.resolution.is_none() {
                let owner = self.path(&record.id, "sender")?;
                if owner.try_exists().map_err(io)?
                    && fs::read_to_string(owner).map_err(io)? == sender
                {
                    return Err(Error::Duplicate);
                }
            }
        }
        write_once(&self.path(&id, "sender")?, sender.as_bytes())?;
        let raw = review.approve(now, self, signer)?;
        if raw.is_empty() || raw.len() > 1_048_576 {
            return Err(Error::Invalid);
        }
        tonlib_core::cell::BagOfCells::parse(&raw)
            .and_then(|b| b.single_root())
            .map_err(|_| Error::Invalid)?;
        let signed = SignedPayment {
            id,
            sender,
            expires,
            boc: base64::engine::general_purpose::STANDARD.encode(raw),
        };
        write_once(
            &self.path(&signed.id, "signed")?,
            &serde_json::to_vec(&signed).map_err(|_| Error::Invalid)?,
        )?;
        Ok(signed)
    }
    pub fn signed(&self, id: &str) -> Result<SignedPayment> {
        let v: SignedPayment =
            serde_json::from_slice(&fs::read(self.path(id, "signed")?).map_err(io)?)
                .map_err(|_| Error::Invalid)?;
        if v.id != id || v.sender != fs::read_to_string(self.path(id, "sender")?).map_err(io)? {
            return Err(Error::Mismatch);
        }
        Ok(v)
    }
    pub fn by_sender(&self, sender: &str) -> Result<Vec<Record>> {
        let mut rows = Vec::new();
        for record in self.list_payments()? {
            let file = self.path(&record.id, "sender")?;
            if file.try_exists().map_err(io)? && fs::read_to_string(file).map_err(io)? == sender {
                rows.push(record)
            }
        }
        Ok(rows)
    }
    /// Explicitly report an already externally sent BOC once. Never retry a POST.
    pub fn report_sent(
        &self,
        client: &Client<'_>,
        id: &str,
        page: &str,
        account: &serde_json::Value,
        device: &serde_json::Value,
    ) -> Result<()> {
        let _guard = self.lock()?;
        let record = self.get_payment(id)?.ok_or(Error::Invalid)?;
        if record.confirmed
            || record
                .resolution
                .is_some_and(|v| v.outcome == Outcome::NotBroadcast)
        {
            return Err(Error::Duplicate);
        }
        let signed = self.signed(id)?;
        if account["address"] != signed.sender || !device.is_object() {
            return Err(Error::Mismatch);
        }
        crate::transport::validate_relative_path(page)?;
        write_once(&self.path(id, "reported")?, id.as_bytes())?;
        client.call(
            page,
            "confirmReq",
            &[
                ("id", id.into()),
                ("account", account.to_string()),
                ("device", device.to_string()),
                ("boc", signed.boc),
            ],
        )?;
        Ok(())
    }
    pub fn poll(
        &mut self,
        client: &Client<'_>,
        id: &str,
        page: &str,
        method: &str,
        attempts: u8,
    ) -> Result<bool> {
        if !(1..=30).contains(&attempts) {
            return Err(Error::Invalid);
        }
        for n in 0..attempts {
            if n > 0 {
                std::thread::sleep(std::time::Duration::from_secs(2))
            }
            if self.reconcile_payment(client, id, page, method)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}
