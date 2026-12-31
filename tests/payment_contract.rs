use fragment_api::{purchases::*, wallet::*, Error, Result, Transport};
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};

fn expected() -> Expected {
    Expected {
        sender: "payer".into(),
        principal: 100,
        balance: 125,
        gas_reserve: 10,
        max_messages: 4,
        messages: vec![
            Message {
                address: "merchant".into(),
                amount: 100,
                payload: Some("memo".into()),
                state_init: None,
            },
            Message {
                address: "fee".into(),
                amount: 15,
                payload: None,
                state_init: None,
            },
        ],
    }
}
fn invoice() -> Value {
    json!({"transaction":{"from":"payer","validUntil":100,"messages":[{"address":"merchant","amount":"100","payload":"memo"},{"address":"fee","amount":15}]}})
}
struct Mock(RefCell<Vec<String>>);
impl Transport for Mock {
    fn get(&self, _: &str) -> Result<String> {
        panic!()
    }
    fn api(&self, page: &str, method: &str, data: &[(&str, String)]) -> Result<Value> {
        assert!(page.starts_with('/'));
        self.0.borrow_mut().push(method.into());
        Ok(if method.starts_with("search") {
            json!({"found":{"recipient":"target"}})
        } else if method.starts_with("init") {
            assert!(data
                .iter()
                .any(|(k, v)| matches!(*k, "recipient" | "account") && v == "target"));
            json!({"req_id":"abc","amount":"0.000000100"})
        } else if method.ends_with("Link") {
            assert!(data.contains(&("id", "abc".into())));
            invoice()
        } else {
            json!({})
        })
    }
}
#[test]
fn unsigned_flows_preserve_all_messages() {
    for (product, link) in [
        (Product::Stars(50), "getBuyStarsLink"),
        (Product::Premium(3), "getGiftPremiumLink"),
        (
            Product::StarsGiveaway {
                stars: 500,
                winners: 5,
            },
            "getGiveawayStarsLink",
        ),
        (
            Product::PremiumGiveaway {
                months: 6,
                winners: 2,
            },
            "getGiveawayPremiumLink",
        ),
        (Product::Ads(10), "getAdsRechargeLink"),
        (Product::Gateway(5), "getGatewayRechargeLink"),
    ] {
        let mock = Mock(RefCell::default());
        let review = Purchases(&mock)
            .prepare(
                Order {
                    product,
                    target: "target",
                    recipient: "target",
                    account: &json!({"address":"payer"}),
                    device: &json!({}),
                    show_sender: false,
                },
                expected(),
                1,
            )
            .unwrap();
        assert_eq!(review.total(), 115);
        assert_eq!(review.messages().len(), 2);
        assert_eq!(review.messages()[0].payload.as_deref(), Some("memo"));
        assert_eq!(mock.0.borrow().last().unwrap(), link);
    }
}
#[test]
fn invalid_orders_never_call_transport() {
    let mock = Mock(RefCell::default());
    for p in [
        Product::Stars(49),
        Product::Premium(4),
        Product::StarsGiveaway {
            stars: 500,
            winners: 6,
        },
        Product::Gateway(0),
        Product::Ads(0),
    ] {
        assert_eq!(Purchases(&mock).resolve(p, "abc"), Err(Error::Invalid));
    }
    assert!(mock.0.borrow().is_empty());
}
#[test]
fn exact_decimal() {
    assert_eq!(nanoton("1.12"), Ok(1120000000));
    for s in ["-1", "0.0000000001", "1e2", "18446744074", "1."] {
        assert!(nanoton(s).is_err())
    }
}
#[test]
fn mismatch_expiry_and_gas() {
    for (pointer, value) in [
        ("/transaction/messages/0/address", json!("bad")),
        ("/transaction/messages/0/amount", json!(101)),
        ("/transaction/from", json!("bad")),
        ("/transaction/validUntil", json!(1)),
        ("/transaction/messages/0/payload", json!("wrong")),
    ] {
        let mut v = invoice();
        *v.pointer_mut(pointer).unwrap() = value;
        assert!(Review::verify("id", &v, expected(), 1).is_err());
    }
    let mut e = expected();
    e.balance -= 1;
    assert!(Review::verify("id", &invoice(), e, 1).is_err());
}
struct Claims(Cell<bool>);
impl Reservations for Claims {
    fn claim(&self, _: &str) -> Result<()> {
        if self.0.replace(true) {
            Err(Error::Duplicate)
        } else {
            Ok(())
        }
    }
}
struct Fail;
impl ExternalSigner for Fail {
    fn address(&self) -> &str {
        "payer"
    }
    fn sign(&self, _: &Review) -> Result<Vec<u8>> {
        Err(Error::Transport)
    }
}
#[test]
fn ambiguous_failure_stays_reserved() {
    let store = Claims(Cell::new(false));
    let attempt = |now| {
        Review::verify("id", &invoice(), expected(), 1)
            .unwrap()
            .approve(now, &store, &Fail)
    };
    assert_eq!(attempt(100), Err(Error::Expired));
    assert_eq!(attempt(2), Err(Error::Transport));
    assert_eq!(attempt(3), Err(Error::Duplicate));
}
#[test]
fn batch_rejects_duplicates_overflow_and_low_balance() {
    let review = |id| Review::verify(id, &invoice(), expected(), 1).unwrap();
    assert!(matches!(
        Batch::new(vec![review("a"), review("a")], 4, 240, 10, 1),
        Err(Error::Duplicate)
    ));
    assert!(Batch::new(vec![review("a"), review("b")], 3, 240, 10, 1).is_err());
    assert!(Batch::new(vec![review("a"), review("b")], 4, 239, 10, 1).is_err());
    assert!(Batch::new(vec![review("a")], 4, u64::MAX, u64::MAX, 1).is_err());
    assert_eq!(
        Batch::new(vec![review("a"), review("b")], 4, 240, 10, 1)
            .unwrap()
            .total(),
        230
    );
}
#[test]
fn external_chain_precision_and_expiry() {
    let html=json!({"s":{"invoiceReqId":"a","invoiceAddress":"payee","invoiceToken":"token","invoiceChainId":56,"invoiceAmount":"0xde0b6b3a7640000","invoiceExpiresAt":5}}).to_string();
    let parse = |method, now| ExternalInvoice::parse("/stars/buy", &html, method, "a", now);
    let invoice = parse("usdt_bsc", 1).unwrap();
    assert_eq!(
        (invoice.raw, invoice.decimals),
        (1_000_000_000_000_000_000, 18)
    );
    assert!(matches!(parse("usdt_eth", 1), Err(Error::Mismatch)));
    assert!(matches!(parse("usdt_bsc", 5), Err(Error::Expired)));
}
struct Provider;
impl TonProvider for Provider {
    fn wallet(&self, address: &str) -> Result<WalletState> {
        Ok(WalletState {
            address: address.into(),
            nanoton: 125,
            usdt_units: 1000000,
        })
    }
}
struct TokenMock;
impl Transport for TokenMock {
    fn get(&self, _: &str) -> Result<String> {
        panic!()
    }
    fn api(&self, _: &str, method: &str, data: &[(&str, String)]) -> Result<Value> {
        Ok(match method {
            "updateStarsBuyState" => json!({}),
            "searchStarsRecipient" => json!({"found":{"recipient":"target"}}),
            "initBuyStarsRequest" => {
                assert!(data.contains(&("payment_method", "usdt_ton".into())));
                json!({"req_id":"a","amount":"1.000000"})
            }
            "getBuyStarsLink" => invoice(),
            _ => panic!("unexpected method"),
        })
    }
}
struct Verifier(bool);
impl JettonVerifier for Verifier {
    fn verify_usdt(&self, _: &Review, recipient: &str, units: u64) -> Result<()> {
        if self.0 && recipient == "target" && units == 1000000 {
            Ok(())
        } else {
            Err(Error::Mismatch)
        }
    }
}
#[test]
fn token_verification_is_mandatory() {
    let run = |valid, units| {
        let mut gas = expected();
        gas.principal = 0;
        Purchases(&TokenMock).prepare_usdt(
            Order {
                product: Product::Stars(50),
                target: "example",
                recipient: "target",
                account: &json!({"address":"payer"}),
                device: &json!({}),
                show_sender: false,
            },
            gas,
            units,
            &Provider,
            &Verifier(valid),
            1,
        )
    };
    assert!(run(false, 1000000).is_err());
    assert!(run(true, 1000001).is_err());
    assert_eq!(run(true, 1000000).unwrap().review().total(), 115);
}
