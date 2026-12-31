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
