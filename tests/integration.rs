use fragment_api::{client::*, wallet::*, Error, Result, Transport};
use serde_json::{json, Value};
use std::cell::RefCell;
struct Fixture {
    calls: RefCell<Vec<String>>,
    kyc: bool,
}
impl Transport for Fixture {
    fn get(&self, path: &str) -> Result<String> {
        assert_eq!(path, "/stars/withdraw?transaction=unit");
        Ok(json!({"h":"","s":{"mode":"new","transaction":"unit","withdrawalData":"opaque","need_verify":self.kyc}}).to_string())
    }
    fn api(&self, _: &str, method: &str, data: &[(&str, String)]) -> Result<Value> {
        self.calls.borrow_mut().push(method.into());
        Ok(match method {
            "initStarsRevenueWithdrawalRequest" => {
                assert!(data.contains(&("withdrawal_data", "opaque".into())));
                assert!(data.contains(&("wallet_address", "payer".into())));
                if data.contains(&("confirm_hash", "challenge".into())) {
                    json!({"ok":true})
                } else {
                    json!({"confirm_hash":"challenge","confirm_message":"Review destination"})
                }
            }
            "getBidLink" => {
                json!({"confirm_params":{"id":"bid1"},"transaction":{"validUntil":20,"messages":[{"address":"auction","amount":1000000000}]}})
            }
            "tonTerminateSession" => json!({"ok":true}),
            _ => panic!("unexpected method"),
        })
    }
}
struct Once(RefCell<Vec<String>>);
impl Reservations for Once {
    fn claim(&self, id: &str) -> Result<()> {
        let mut ids = self.0.borrow_mut();
        if ids.iter().any(|s| s == id) {
            return Err(Error::Duplicate);
        }
        ids.push(id.into());
        Ok(())
    }
}
const LINK: &str = "https://fragment.com/stars/withdraw?transaction=unit";
#[test]
fn withdrawal_is_explicit() {
    let f = Fixture {
        calls: RefCell::default(),
        kyc: false,
    };
    let c = Client(&f);
    let w = Withdrawal::inspect(&c, LINK).unwrap();
    assert!(f.calls.borrow().is_empty());
    let challenge = w.prepare(&c, "payer", false).unwrap();
    assert_eq!(challenge.message(), "Review destination");
    assert_eq!(f.calls.borrow().len(), 1);
    assert_eq!(
        challenge.confirm(&c, &Once(RefCell::default())).unwrap()["ok"],
        true
    );
    assert_eq!(f.calls.borrow().len(), 2);
}
#[test]
fn kyc_and_bad_links_stop_before_post() {
    let f = Fixture {
        calls: RefCell::default(),
        kyc: true,
    };
    let c = Client(&f);
    for url in [
        "http://fragment.com/ads/withdraw?transaction=unit",
        "https://fragment.com.invalid/stars/withdraw?transaction=unit",
        &format!("{LINK}&transaction=x"),
    ] {
        assert!(Withdrawal::inspect(&c, url).is_err());
    }
    assert!(matches!(
        Withdrawal::inspect(&c, LINK)
            .unwrap()
            .prepare(&c, "payer", false),
        Err(Error::Unauthorized)
    ));
    assert!(f.calls.borrow().is_empty());
}
#[test]
fn unsigned_bid_and_session() {
    let f = Fixture {
        calls: RefCell::default(),
        kyc: false,
    };
    let c = Client(&f);
    c.session(SessionAction::Terminate("sample")).unwrap();
    let e = Expected {
        sender: "payer".into(),
        principal: 1000000000,
        balance: 1000000010,
        gas_reserve: 10,
        max_messages: 4,
        messages: vec![Message {
            address: "auction".into(),
            amount: 1000000000,
            payload: None,
            state_init: None,
        }],
    };
    let review = c
        .prepare_market(
            &Item {
                kind: 1,
                slug: "example",
            },
            Market::Bid(1),
            Payer {
                account: &json!({"address":"payer"}),
                device: &json!({}),
            },
            e,
            1,
        )
        .unwrap();
    assert_eq!(review.id(), "bid1");
    assert_eq!(review.messages().len(), 1);
}
