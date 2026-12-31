use crate::{
    wallet::{Expected, Review},
    Error, Result, Transport,
};
use serde_json::Value;

#[derive(Clone, Copy)]
pub enum Product {
    Stars(u32),
    Premium(u8),
    StarsGiveaway { stars: u32, winners: u32 },
    PremiumGiveaway { months: u8, winners: u32 },
    Ads(u32),
    Gateway(u64),
}
type Fields = Vec<(&'static str, String)>;
struct Flow {
    page: String,
    state: &'static str,
    search: Option<&'static str>,
    init: &'static str,
    link: &'static str,
    fields: Fields,
}
impl Product {
    fn flow(self, target: &str) -> Result<Flow> {
        use Product::*;
        let (page, state, search, init, link, fields) = match self {
            Stars(n @ 50..=10_000_000) => (
                "/stars/buy",
                "updateStarsBuyState",
                Some("searchStarsRecipient"),
                "initBuyStarsRequest",
                "getBuyStarsLink",
                vec![("quantity", n.to_string())],
            ),
            Premium(m @ (3 | 6 | 12)) => (
                "/premium/gift",
                "updatePremiumState",
                Some("searchPremiumGiftRecipient"),
                "initGiftPremiumRequest",
                "getGiftPremiumLink",
                vec![("months", m.to_string())],
            ),
            StarsGiveaway { stars, winners }
                if [
                    500, 1000, 1500, 2500, 5000, 10000, 25000, 35000, 50000, 100000, 150000,
                    500000, 1000000,
                ]
                .contains(&stars)
                    && (1..=stars / 100).contains(&winners) =>
            {
                (
                    "/stars/giveaway",
                    "updateStarsGiveawayState",
                    Some("searchStarsGiveawayRecipient"),
                    "initGiveawayStarsRequest",
                    "getGiveawayStarsLink",
                    vec![
                        ("quantity", winners.to_string()),
                        ("stars", stars.to_string()),
                    ],
                )
            }
            PremiumGiveaway {
                months: m @ (3 | 6 | 12),
                winners: w @ 1..=24000,
            } => (
                "/premium/giveaway",
                "updatePremiumGiveawayState",
                Some("searchPremiumGiveawayRecipient"),
                "initGiveawayPremiumRequest",
                "getGiveawayPremiumLink",
                vec![("quantity", w.to_string()), ("months", m.to_string())],
            ),
            Ads(n @ 1..=1_000_000_000) => (
                "/ads/pay",
                "updateAdsState",
                None,
                "initAdsRechargeRequest",
                "getAdsRechargeLink",
                vec![("amount", n.to_string())],
            ),
            Gateway(n @ 1..=1_000_000_000_000) => (
                "/gateway",
                "updateGatewayState",
                None,
                "initGatewayRechargeRequest",
                "getGatewayRechargeLink",
                vec![("credits", n.to_string())],
            ),
            _ => return Err(Error::Invalid),
        };
        if target.trim().is_empty() || target.chars().any(char::is_control) {
            return Err(Error::Invalid);
        }
        let page = if matches!(self, Ads(_)) {
            format!(
                "{}?{}",
                page,
                url::form_urlencoded::Serializer::new(String::new())
                    .append_pair("account", target)
                    .finish()
            )
        } else {
            page.into()
        };
        Ok(Flow {
            page,
            state,
            search,
            init,
            link,
            fields,
        })
    }
}

pub fn nanoton(s: &str) -> Result<u64> {
    let (whole, fraction) = s.split_once('.').unwrap_or((s, ""));
    if whole.is_empty()
        || fraction.len() > 9
        || s.ends_with('.')
        || !whole
            .bytes()
            .chain(fraction.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return Err(Error::Invalid);
    }
    format!("{whole}{fraction:0<9}")
        .parse()
        .map_err(|_| Error::Invalid)
}
fn required(v: &Value) -> Result<&str> {
    v.as_str()
        .filter(|s| !s.trim().is_empty())
        .ok_or(Error::Api)
}
fn query(target: &str) -> Result<String> {
    let mut name = target.trim();
    for prefix in ["https://t.me/", "http://t.me/", "t.me/"] {
        if let Some(rest) = name.strip_prefix(prefix) {
            name = rest;
            break;
        }
    }
    name = name.trim_start_matches('@').trim_end_matches('/');
    if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return Err(Error::Invalid);
    }
    Ok(name.into())
}
pub struct Order<'a> {
    pub product: Product,
    pub target: &'a str,
    /// Previously verified Fragment recipient ID or recharge account.
    pub recipient: &'a str,
    pub account: &'a Value,
    pub device: &'a Value,
    pub show_sender: bool,
}
pub struct Purchases<'a>(pub &'a dyn Transport);
pub struct Recipient {
    pub id: String,
    pub name: Option<String>,
    pub photo_url: Option<String>,
}
impl Purchases<'_> {
    pub fn resolve(&self, product: Product, target: &str) -> Result<String> {
        Ok(self.recipient(product, target)?.id)
    }
    pub fn recipient(&self, product: Product, target: &str) -> Result<Recipient> {
        let f = product.flow(target)?;
        let Some(search) = f.search else {
            return Ok(Recipient {
                id: target.into(),
                name: None,
                photo_url: None,
            });
        };
        let mut data = vec![("query", query(target)?)];
        match product {
            Product::Stars(_) => data.push(("quantity", String::new())),
            Product::Premium(_) | Product::PremiumGiveaway { .. } => data.extend(f.fields),
            _ => {}
        }
        let result = crate::client::Client(self.0).call(&f.page, search, &data)?;
        let found = &result["found"];
        let photo_url = found["photo"].as_str().and_then(|s| {
            let doc = scraper::Html::parse_fragment(s);
            let sel = scraper::Selector::parse("img[src]").ok()?;
            let url = url::Url::parse(doc.select(&sel).next()?.value().attr("src")?).ok()?;
            (url.scheme() == "https").then(|| url.to_string())
        });
        Ok(Recipient {
            id: required(&found["recipient"])?.into(),
            name: found["name"].as_str().map(String::from),
            photo_url,
        })
    }

    fn initialize(&self, order: &Order<'_>, method: &str) -> Result<(Flow, Value)> {
        let f = order.product.flow(order.target)?;
        if f.search.is_some() {
            query(order.target)?;
        }
        let call = |method: &str, data: &[(&str, String)]| {
            crate::client::Client(self.0).call(&f.page, method, data)
        };
        let dh = std::time::UNIX_EPOCH
            .elapsed()
            .map_err(|_| Error::Invalid)?
            .as_nanos();
        call(
            f.state,
            &[
                ("mode", "new".into()),
                ("lv", "false".into()),
                ("dh", dh.to_string()),
            ],
        )?;
        let recipient = self.resolve(order.product, order.target)?;
        if recipient != order.recipient {
            return Err(Error::Mismatch);
        }
        let mut fields = f.fields.clone();
        match order.product {
            Product::StarsGiveaway { .. } => {
                call("updateStarsGiveawayPrices", &fields)?;
            }
            Product::PremiumGiveaway { .. } => {
                call("updatePremiumGiveawayPrices", &fields[..1])?;
            }
            _ => {}
        }
        fields.push((
            if f.search.is_some() {
                "recipient"
            } else {
                "account"
            },
            recipient,
        ));
        if !matches!(order.product, Product::Gateway(_)) {
            fields.push(("payment_method", method.into()));
        }
        let init = call(f.init, &fields)?;
        Ok((f, init))
    }
    pub fn prepare(&self, order: Order<'_>, expected: Expected, now: u64) -> Result<Review> {
        if order.account["address"] != expected.sender
            || !order.device.is_object()
            || order.recipient.trim().is_empty()
        {
            return Err(Error::Mismatch);
        }
        let (f, init) = self.initialize(&order, "ton")?;
        let call = |method: &str, data: &[(&str, String)]| {
            crate::client::Client(self.0).call(&f.page, method, data)
        };
        let id = required(&init["req_id"])?;
        let price = match (&init["amount"], order.product) {
            (Value::Null, Product::Ads(n)) => u64::from(n) * 1_000_000_000,
            (Value::String(s), _) => nanoton(s)?,
            (v, _) => v
                .as_u64()
                .and_then(|n| n.checked_mul(1_000_000_000))
                .ok_or(Error::Invalid)?,
        };
        if price != expected.principal || price == 0 {
            return Err(Error::Mismatch);
        }
        let tx = call(
            f.link,
            &[
                ("account", order.account.to_string()),
                ("device", order.device.to_string()),
                ("transaction", "1".into()),
                ("id", id.into()),
                ("show_sender", u8::from(order.show_sender).to_string()),
            ],
        )?;
        if tx.get("req_id").is_some_and(|v| v != id) {
            return Err(Error::Mismatch);
        }
        Review::verify(id, &tx, expected, now)
    }

    pub fn invoice_status(&self, page: &str, id: &str, previous: &str) -> Result<String> {
        if id.trim().is_empty() {
            return Err(Error::Invalid);
        }
        let v = crate::client::Client(self.0).call(
            page,
            "checkInvoiceStatus",
            &[("req_id", id.into()), ("status", previous.into())],
        )?;
        if v.get("req_id")
            .or_else(|| v.get("id"))
            .is_some_and(|v| v != id)
        {
            return Err(Error::Mismatch);
        }
        Ok(required(&v["status"])?.into())
    }
    pub fn gateway_price(&self, account: &str, credits: u64) -> Result<Value> {
        let mut f = Product::Gateway(credits).flow(account)?;
        f.fields.push(("account", account.into()));
        let v = crate::client::Client(self.0).call(&f.page, "updateGatewayPrices", &f.fields)?;
        if v["price"].is_null() {
            return Err(Error::Api);
        }
        Ok(v)
    }
}

/// External invoices are read-only. No token transfer or signature is generated.
pub struct ExternalInvoice {
    pub id: String,
    pub address: String,
    pub token: String,
    pub raw: u128,
    pub decimals: u8,
    pub chain: u64,
    pub expires: u64,
    pub page: String,
}
fn network(method: &str) -> Result<u64> {
    match method {
        "usdt_eth" | "usdc_eth" => Ok(1),
        "usdt_pol" | "usdc_pol" => Ok(137),
        "usdt_bsc" => Ok(56),
        "usdc_base" => Ok(8453),
        "usdt_tron" => Ok(728126428),
        _ => Err(Error::Invalid),
    }
}
impl ExternalInvoice {
    pub fn parse(page: &str, html: &str, method: &str, id: &str, now: u64) -> Result<Self> {
        let chain = network(method)?;
        let (_, v) = crate::catalog::parse_page_response(html)?;
        if required(&v["invoiceReqId"])? != id
            || crate::wallet::units(&v["invoiceChainId"])? != chain
            || v.get("invoiceNetwork")
                .and_then(Value::as_str)
                .unwrap_or("evm")
                != if chain == 728126428 { "tron" } else { "evm" }
        {
            return Err(Error::Mismatch);
        }
        let hex = required(&v["invoiceAmount"])?;
        let hex = hex.strip_prefix("0x").unwrap_or(hex);
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Error::Invalid);
        }
        let raw = u128::from_str_radix(hex, 16).map_err(|_| Error::Invalid)?;
        let decimals = v
            .get("invoiceTokenDecimals")
            .map(crate::wallet::units)
            .transpose()?
            .unwrap_or(if chain == 56 { 18 } else { 6 });
        if raw == 0 || decimals > 36 {
            return Err(Error::Invalid);
        }
        let expires = crate::wallet::units(&v["invoiceExpiresAt"])?;
        if expires <= now {
            return Err(Error::Expired);
        }
        Ok(Self {
            id: id.into(),
            address: required(&v["invoiceAddress"])?.into(),
            token: required(&v["invoiceToken"])?.into(),
            raw,
            decimals: decimals as u8,
            chain,
            expires,
            page: page.into(),
        })
    }
}
impl Purchases<'_> {
    pub fn external(&self, order: Order<'_>, method: &str, now: u64) -> Result<ExternalInvoice> {
        network(method)?;
        if matches!(order.product, Product::Gateway(_)) {
            return Err(Error::Invalid);
        }
        let (f, init) = self.initialize(&order, method)?;
        let id = required(&init["req_id"])?;
        let page = if matches!(order.product, Product::Ads(_)) {
            if init["evm"] != true {
                return Err(Error::Mismatch);
            }
            f.page
        } else {
            crate::client::Client(self.0).call(
                &f.page,
                f.link,
                &[
                    ("id", id.into()),
                    ("transaction", "1".into()),
                    ("show_sender", u8::from(order.show_sender).to_string()),
                ],
            )?;
            let mut query = url::form_urlencoded::Serializer::new(String::new());
            query.append_pair("recipient", order.recipient);
            for (k, v) in f.fields {
                let name = match (order.product, k) {
                    (Product::PremiumGiveaway { .. }, "quantity") => "winners",
                    (_, "stars") => "amount",
                    _ => k,
                };
                query.append_pair(name, &v);
            }
            format!("{}?{}", f.page, query.finish())
        };
        ExternalInvoice::parse(&page, &self.0.get(&page)?, method, id, now)
    }
}

/// Implement with an independently reviewed TON cell decoder. Verify the
/// jetton master, token wallet, destination and exact transfer amount.
pub trait JettonVerifier {
    fn verify_usdt(&self, review: &Review, recipient: &str, units: u64) -> Result<()>;
}
pub struct TokenInvoice {
    review: Review,
    units: u64,
}
impl TokenInvoice {
    pub fn review(&self) -> &Review {
        &self.review
    }
    pub fn units(&self) -> u64 {
        self.units
    }
    pub fn approve(
        self,
        now: u64,
        store: &dyn crate::wallet::Reservations,
        signer: &dyn crate::wallet::ExternalSigner,
    ) -> Result<Vec<u8>> {
        self.review.approve(now, store, signer)
    }
}
impl Purchases<'_> {
    pub fn prepare_usdt(
        &self,
        order: Order<'_>,
        mut gas: Expected,
        units: u64,
        provider: &dyn crate::wallet::TonProvider,
        verifier: &dyn JettonVerifier,
        now: u64,
    ) -> Result<TokenInvoice> {
        if matches!(order.product, Product::Gateway(_))
            || units == 0
            || gas.principal != 0
            || order.account["address"] != gas.sender
            || !order.device.is_object()
        {
            return Err(Error::Invalid);
        }
        let state = crate::wallet::get_wallet(provider, &gas.sender)?;
        if state.usdt_units < units {
            return Err(Error::Mismatch);
        }
        gas.balance = state.nanoton;
        let (flow, init) = self.initialize(&order, "usdt_ton")?;
        let id = required(&init["req_id"])?;
        let amount = required(&init["amount"])?;
        if amount.split_once('.').is_some_and(|(_, f)| f.len() > 6)
            || nanoton(amount)? / 1000 != units
        {
            return Err(Error::Mismatch);
        }
        let tx = crate::client::Client(self.0).call(
            &flow.page,
            flow.link,
            &[
                ("account", order.account.to_string()),
                ("device", order.device.to_string()),
                ("transaction", "1".into()),
                ("id", id.into()),
                ("show_sender", u8::from(order.show_sender).to_string()),
            ],
        )?;
        let review = Review::verify(id, &tx, gas, now)?;
        verifier.verify_usdt(&review, order.recipient, units)?;
        Ok(TokenInvoice { review, units })
    }
}

impl Purchases<'_> {
    pub fn prepare_batch(
        &self,
        orders: Vec<(Order<'_>, Expected)>,
        capacity: usize,
        balance: u64,
        reserve: u64,
        now: u64,
    ) -> Result<crate::wallet::Batch> {
        if orders.is_empty() || orders.len() > capacity {
            return Err(Error::Invalid);
        }
        let sender = &orders[0].1.sender;
        for (order, expected) in &orders {
            if !matches!(order.product, Product::Stars(_) | Product::Premium(_))
                || &expected.sender != sender
                || order.account["address"] != *sender
                || order.recipient.trim().is_empty()
                || !order.device.is_object()
            {
                return Err(Error::Invalid);
            }
            order.product.flow(order.target)?;
            query(order.target)?;
        }
        let items = orders
            .into_iter()
            .map(|(o, e)| self.prepare(o, e, now))
            .collect::<Result<Vec<_>>>()?;
        crate::wallet::Batch::new(items, capacity, balance, reserve, now)
    }
}
pub struct TokenBatch {
    batch: crate::wallet::Batch,
    units: u64,
}
impl TokenBatch {
    pub fn new(
        items: Vec<TokenInvoice>,
        provider: &dyn crate::wallet::TonProvider,
        capacity: usize,
        reserve: u64,
        now: u64,
    ) -> Result<Self> {
        let owner = items.first().ok_or(Error::Invalid)?.review.sender();
        let state = crate::wallet::get_wallet(provider, owner)?;
        let units = items.iter().try_fold(0u64, |total, item| {
            total.checked_add(item.units).ok_or(Error::Invalid)
        })?;
        if units > state.usdt_units {
            return Err(Error::Mismatch);
        }
        let batch = crate::wallet::Batch::new(
            items.into_iter().map(|i| i.review).collect(),
            capacity,
            state.nanoton,
            reserve,
            now,
        )?;
        Ok(Self { batch, units })
    }
    pub fn units(&self) -> u64 {
        self.units
    }
    pub fn batch(&self) -> &crate::wallet::Batch {
        &self.batch
    }
    pub fn approve(
        self,
        now: u64,
        store: &dyn crate::wallet::Reservations,
        signer: &dyn crate::wallet::BatchSigner,
    ) -> Result<Vec<u8>> {
        self.batch.approve(now, store, signer)
    }
}
