use crate::{
    wallet::{Expected, Reservations, Review},
    Error, Result, Transport,
};
use serde_json::Value;

type Fields = Vec<(&'static str, String)>;

pub struct Client<'a>(pub &'a dyn Transport);
fn required(v: &Value) -> Result<&str> {
    v.as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or(Error::Api)
}
impl Client<'_> {
    pub fn call(&self, page: &str, method: &str, fields: &[(&str, String)]) -> Result<Value> {
        let v = self.0.api(page, method, fields)?;
        crate::transport::classify_api_error(&v, Some(method))?;
        if v.get("need_verify")
            .is_some_and(|x| x != false && !x.is_null())
        {
            return Err(Error::Unauthorized);
        }
        Ok(v)
    }
    pub fn session(&self, action: SessionAction<'_>) -> Result<()> {
        let (page, method, fields) = match action {
            SessionAction::LinkWallet => ("/my/profile", "linkWallet", vec![]),
            SessionAction::DisconnectWallet => ("/", "tonLogOut", vec![]),
            SessionAction::Logout => ("/", "logOut", vec![]),
            SessionAction::Terminate(id) if !id.trim().is_empty() => (
                "/my/sessions",
                "tonTerminateSession",
                vec![("session_id", id.into())],
            ),
            _ => return Err(Error::Invalid),
        };
        if self.call(page, method, &fields)?["ok"] != true {
            return Err(Error::Api);
        }
        match action {
            SessionAction::Logout => self.0.forget_session(false),
            SessionAction::DisconnectWallet => self.0.forget_session(true),
            _ => Ok(()),
        }
    }
    pub fn confirm_request(&self, page: &str, id: &str, boc: &str) -> Result<Value> {
        if id.trim().is_empty() || boc.trim().is_empty() {
            return Err(Error::Invalid);
        }
        self.call(
            page,
            "confirmReq",
            &[("id", id.into()), ("boc", boc.into())],
        )
    }
    pub fn assign(&self, item: &Item<'_>, to: Option<&str>) -> Result<Value> {
        let (page, mut fields) = item.fields()?;
        if let Some(account) = to {
            if account.trim().is_empty() {
                return Err(Error::Invalid);
            }
            fields.push(("assign_to", account.into()));
        }
        self.call(&page, "assignToTgAccount", &fields)
    }
    pub fn prepare_market(
        &self,
        item: &Item<'_>,
        action: Market<'_>,
        payer: Payer<'_>,
        expected: Expected,
        now: u64,
    ) -> Result<Review> {
        let (mut page, mut fields) = item.fields()?;
        if payer.account["address"] != expected.sender || !payer.device.is_object() {
            return Err(Error::Mismatch);
        }
        let principal = match action {
            Market::Bid(n) | Market::Offer(n) if (1..=1_000_000_000_000).contains(&n) => {
                n.checked_mul(1_000_000_000).ok_or(Error::Invalid)?
            }
            Market::Bid(_) | Market::Offer(_) => return Err(Error::Invalid),
            _ => 0,
        };
        if expected.principal != principal {
            return Err(Error::Mismatch);
        }
        let mut request = None;
        let method = match action {
            Market::Bid(n) => {
                fields.push(("bid", n.to_string()));
                "getBidLink"
            }
            Market::Offer(n) => {
                let init = self.call(&page, "initOfferRequest", &fields)?;
                let id = required(&init["req_id"])?.to_owned();
                fields = vec![("id", id.clone()), ("amount", n.to_string())];
                request = Some(id);
                "getOfferLink"
            }
            Market::Cancel => "getCancelAuctionLink",
            Market::List { min, max } => {
                if min == 0
                    || min > 1_000_000_000_000
                    || max > 1_000_000_000_000
                    || (max != 0 && max < min)
                {
                    return Err(Error::Invalid);
                }
                fields.push(("auction", (max == 0).to_string()));
                if self.call(&page, "canSellItem", &fields)?["ok"] != true {
                    return Err(Error::Unauthorized);
                }
                fields.pop();
                fields.extend([
                    ("min_amount", min.to_string()),
                    ("max_amount", max.to_string()),
                ]);
                "getStartAuctionLink"
            }
            Market::TransferGift {
                query,
                recipient,
                show_sender,
            } => {
                if item.kind != 5 || query.trim().is_empty() || recipient.is_empty() {
                    return Err(Error::Invalid);
                }
                let found = self.call(
                    "/",
                    "searchNftTransferRecipient",
                    &[("query", query.into())],
                )?;
                if required(&found["found"]["recipient"])? != recipient {
                    return Err(Error::Mismatch);
                }
                let init = self.call(
                    &format!("{page}/transfer"),
                    "initNftTransferRequest",
                    &[("slug", item.slug.into()), ("recipient", recipient.into())],
                )?;
                let id = required(&init["req_id"])?.to_owned();
                fields = vec![
                    ("id", id.clone()),
                    ("show_sender", u8::from(show_sender).to_string()),
                ];
                request = Some(id);
                page = "/".into();
                "getNftTransferLink"
            }
        };
        fields.extend([
            ("account", payer.account.to_string()),
            ("device", payer.device.to_string()),
            ("transaction", "1".into()),
        ]);
        let tx = self.call(&page, method, &fields)?;
        let id = request
            .as_deref()
            .or_else(|| tx["confirm_params"]["id"].as_str())
            .or_else(|| tx["req_id"].as_str())
            .ok_or(Error::Api)?;
        Review::verify(id, &tx, expected, now)
    }
}
pub enum SessionAction<'a> {
    LinkWallet,
    DisconnectWallet,
    Logout,
    Terminate(&'a str),
}
pub struct Payer<'a> {
    pub account: &'a Value,
    pub device: &'a Value,
}
pub struct Item<'a> {
    pub kind: u8,
    pub slug: &'a str,
}
impl Item<'_> {
    fn fields(&self) -> Result<(String, Fields)> {
        let prefix = match self.kind {
            1 => "username",
            3 => "number",
            5 => "gift",
            _ => return Err(Error::Invalid),
        };
        if self.slug.is_empty()
            || !self
                .slug
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"_+-".contains(&c))
        {
            return Err(Error::Invalid);
        }
        Ok((
            format!("/{prefix}/{}", self.slug),
            vec![
                ("type", self.kind.to_string()),
                ("username", self.slug.into()),
            ],
        ))
    }
}
pub enum Market<'a> {
    Bid(u64),
    Offer(u64),
    Cancel,
    List {
        min: u64,
        max: u64,
    },
    TransferGift {
        query: &'a str,
        recipient: &'a str,
        show_sender: bool,
    },
}

pub struct Withdrawal {
    page: String,
    method: &'static str,
    fields: Fields,
    pub amount: Option<String>,
    pub currency: Option<String>,
    destination: Option<String>,
    kyc_required: bool,
    mode: String,
}
pub struct Challenge {
    request: Withdrawal,
    message: String,
}
impl Challenge {
    pub fn message(&self) -> &str {
        &self.message
    }
    pub fn confirm(self, client: &Client<'_>, store: &dyn Reservations) -> Result<Value> {
        let w = self.request;
        store.claim(&format!("withdraw:{}:{}", w.method, w.fields[0].1))?;
        client.call(&w.page, w.method, &w.fields)
    }
}
impl Withdrawal {
    pub fn destination(&self) -> Option<&str> {
        self.destination.as_deref()
    }
    pub fn kyc_required(&self) -> bool {
        self.kyc_required
    }
    pub fn inspect(client: &Client<'_>, link: &str) -> Result<Self> {
        let url = crate::transport::validate_page_url(link)?;
        let method = match url.path() {
            "/stars/withdraw" => "initStarsRevenueWithdrawalRequest",
            "/ads/withdraw" => "initAdsRevenueWithdrawalRequest",
            "/gift/withdraw" => "initNftWithdrawalRequest",
            _ => return Err(Error::Invalid),
        };
        let mut tokens = url.query_pairs().filter(|(k, _)| k == "transaction");
        let token = tokens.next().ok_or(Error::Invalid)?.1.into_owned();
        if token.trim().is_empty()
            || token.chars().any(char::is_control)
            || tokens.next().is_some()
            || url.fragment().is_some()
        {
            return Err(Error::Invalid);
        }
        let page = format!(
            "{}?{}",
            url.path(),
            url::form_urlencoded::Serializer::new(String::new())
                .append_pair("transaction", &token)
                .finish()
        );
        let html = client.0.get(&page)?;
        let (_, state) = crate::catalog::parse_page_response(&html)?;
        if state["transaction"] != token {
            return Err(Error::Mismatch);
        }
        let doc = scraper::Html::parse_document(&html);
        let field = |name: &str| -> Option<String> {
            let selector =
                scraper::Selector::parse(&format!(".js-withdraw-form input[name='{name}']"))
                    .ok()?;
            doc.select(&selector)
                .next()?
                .value()
                .attr("value")
                .filter(|s| !s.is_empty())
                .map(String::from)
        };
        let kyc_required = state
            .get("need_verify")
            .is_some_and(|v| v != false && !v.is_null());
        let mut fields = vec![("transaction", token)];
        if url.path() == "/stars/withdraw" && !kyc_required {
            let data = state["withdrawalData"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(String::from)
                .or_else(|| field("withdrawal_data"))
                .ok_or(Error::Api)?;
            fields.push(("withdrawal_data", data));
        }
        Ok(Self {
            page,
            method,
            fields,
            kyc_required,
            amount: field("amount"),
            currency: field("currency"),
            destination: field("wallet_address"),
            mode: state["mode"].as_str().unwrap_or("unknown").into(),
        })
    }
    pub fn prepare(
        mut self,
        client: &Client<'_>,
        wallet: &str,
        keep_gift: bool,
    ) -> Result<Challenge> {
        if self.kyc_required {
            return Err(Error::Unauthorized);
        }
        if matches!(self.mode.as_str(), "processing" | "done") {
            return Err(Error::Duplicate);
        }
        if wallet.trim().is_empty() || self.destination.as_deref().is_some_and(|v| v != wallet) {
            return Err(Error::Mismatch);
        }
        self.fields.push(("wallet_address", wallet.into()));
        if self.method == "initNftWithdrawalRequest" {
            self.fields
                .push(("keep_gift", u8::from(keep_gift).to_string()));
        }
        let v = client.call(&self.page, self.method, &self.fields)?;
        self.fields
            .push(("confirm_hash", required(&v["confirm_hash"])?.into()));
        Ok(Challenge {
            request: self,
            message: required(&v["confirm_message"])?.into(),
        })
    }
}

impl Client<'_> {
    /// Prepare only the fee requested by a prior assignment response.
    pub fn assignment_payment(
        &self,
        item: &Item<'_>,
        quote: &Value,
        payer: Payer<'_>,
        expected: Expected,
        now: u64,
    ) -> Result<Review> {
        let (page, _) = item.fields()?;
        let id = required(&quote["req_id"])?;
        if quote["need_pay"] != true
            || expected.principal == 0
            || crate::purchases::nanoton(required(&quote["amount"])?)? != expected.principal
            || payer.account["address"] != expected.sender
            || !payer.device.is_object()
        {
            return Err(Error::Mismatch);
        }
        let tx = self.call(
            &page,
            "getBotUsernameLink",
            &[
                ("id", id.into()),
                ("account", payer.account.to_string()),
                ("device", payer.device.to_string()),
                ("transaction", "1".into()),
            ],
        )?;
        Review::verify(id, &tx, expected, now)
    }
}
