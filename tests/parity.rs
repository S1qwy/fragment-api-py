use base64::Engine;
use fragment_api::{
    auth::{SessionCookies, SessionStorage},
    chain::*,
    journal::{Journal, Outcome},
    purchases::JettonVerifier,
    session::*,
    wallet::*,
    Error, Result,
};
use serde_json::{json, Value};
use tonlib_core::{
    cell::BagOfCells,
    message::{JettonTransferMessage, TonMessage},
};
fn addr(n: u8) -> String {
    format!("0:{n:064x}")
}
fn rows() -> Value {
    json!({"jetton_wallets":[{"owner":addr(1),"address":addr(2),"jetton":USDT_MASTER,"balance":"5000000"}]})
}
fn boc() -> Vec<u8> {
    let mut transfer = JettonTransferMessage::new(&addr(3).parse().unwrap(), &1000000u64.into());
    transfer.response_destination = addr(1).parse().unwrap();
    BagOfCells::from_root(transfer.build().unwrap())
        .serialize(false)
        .unwrap()
}
fn review(id: &str) -> Review {
    let payload = base64::engine::general_purpose::STANDARD.encode(boc());
    let tx = json!({"transaction":{"validUntil":500,"messages":[{"address":addr(2),"amount":50,"payload":payload}]}});
    Review::verify(
        id,
        &tx,
        Expected {
            sender: addr(1),
            principal: 0,
            balance: 100,
            gas_reserve: 10,
            max_messages: 4,
            messages: vec![Message {
                address: addr(2),
                amount: 50,
                payload: Some(payload),
                state_init: None,
            }],
        },
        1,
    )
    .unwrap()
}
#[test]
fn checks_owner_and_master() {
    let a = json!({"accounts":[{"address":addr(1),"balance":"999999999999"}]});
    let state = parse_wallet(&addr(1), &a, &rows()).unwrap();
    assert_eq!((state.nanoton, state.usdt_units), (999999999999, 5000000));
    let mut r = rows();
    r["jetton_wallets"][0]["jetton"] = json!(addr(9));
    assert!(parse_wallet(&addr(1), &a, &r).is_err());
    assert!(parse_wallet(&addr(2), &a, &rows()).is_err());
}
#[test]
fn decodes_real_cell_structure() {
    let r = review("test");
    let verifier = UsdtVerifier::from_response(&addr(1), "recipient", &addr(3), &rows()).unwrap();
    verifier.verify_usdt(&r, "recipient", 1000000).unwrap();
    assert!(verifier.verify_usdt(&r, "recipient", 1000001).is_err());
    assert!(verifier.verify_usdt(&r, "other", 1000000).is_err());
    assert!(
        UsdtVerifier::from_response(&addr(1), "recipient", &addr(4), &rows())
            .unwrap()
            .verify_usdt(&r, "recipient", 1000000)
            .is_err()
    );
}
#[test]
fn file_session_lifecycle() {
    let dir = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let storage = FileSessions::open(dir.path()).unwrap();
    let mut c = SessionCookies::new();
    c.set("example", "synthetic").unwrap();
    assert!(storage.save("../test", &c).is_err());
    storage.save("test", &c).unwrap();
    c.set("example", "updated").unwrap();
    storage.save("test", &c).unwrap();
    assert_eq!(storage.load("test").unwrap(), Some(c));
    storage.delete("test").unwrap();
    assert!(storage.load("test").unwrap().is_none());
}
#[test]
fn rejects_unsafe_config() {
    assert!(RedisSessions::new("redis://localhost", 1).is_err());
    assert!(RedisSessions::new("rediss://localhost/#insecure", 1).is_err());
    assert!(TelegramOAuth::new(std::time::Duration::ZERO).is_err());
}
struct Synthetic(String);
impl ExternalSigner for Synthetic {
    fn address(&self) -> &str {
        &self.0
    }
    fn sign(&self, _: &Review) -> Result<Vec<u8>> {
        Ok(boc())
    }
}
#[test]
fn recovery_blocks_unresolved_sender_across_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let signer = Synthetic(addr(1));
    let first = Journal::open(dir.path())
        .unwrap()
        .approve(review("one"), 1, &signer)
        .unwrap();
    let mut j = Journal::open(dir.path()).unwrap();
    assert_eq!(j.signed("one").unwrap().boc(), first.boc());
    assert!(matches!(
        j.approve(review("two"), 1, &signer),
        Err(Error::Duplicate)
    ));
    j.resolve_payment("one", Outcome::NotBroadcast, "synthetic evidence")
        .unwrap();
    j.approve(review("two"), 1, &signer).unwrap();
    assert_eq!(j.by_sender(&addr(1)).unwrap().len(), 2);
}

struct Fixture(std::cell::Cell<usize>);
impl fragment_api::Transport for Fixture {
    fn get(&self, _: &str) -> Result<String> {
        panic!()
    }
    fn api(&self, _: &str, method: &str, _: &[(&str, String)]) -> Result<Value> {
        self.0.set(self.0.get() + 1);
        Ok(match method {
            "searchStarsRecipient" => {
                json!({"found":{"recipient":"opaque","name":"Fixture","photo":"<img src='https://example.org/a.png'>"}})
            }
            "confirmReq" => json!({"ok":true}),
            "updateStarsBuyState" => json!({"mode":"done","need_update":false,"req_id":"report"}),
            _ => panic!("unexpected request"),
        })
    }
}
#[test]
fn report_once_and_correlate() {
    let dir = tempfile::tempdir().unwrap();
    let mut journal = Journal::open(dir.path()).unwrap();
    journal
        .approve(review("report"), 1, &Synthetic(addr(1)))
        .unwrap();
    let f = Fixture(Default::default());
    let client = fragment_api::client::Client(&f);
    let account = json!({"address":addr(1)});
    journal
        .report_sent(&client, "report", "/stars/buy", &account, &json!({}))
        .unwrap();
    assert_eq!(
        journal.report_sent(&client, "report", "/stars/buy", &account, &json!({})),
        Err(Error::Duplicate)
    );
    assert!(journal
        .poll(&client, "report", "/stars/buy", "updateStarsBuyState", 1)
        .unwrap());
    assert_eq!(f.0.get(), 2);
}
#[test]
fn recipient_profile_and_batch_preflight() {
    use fragment_api::purchases::*;
    let f = Fixture(Default::default());
    let p = Purchases(&f);
    let user = p.recipient(Product::Stars(50), "@fixture").unwrap();
    assert_eq!(user.name.as_deref(), Some("Fixture"));
    assert_eq!(user.photo_url.as_deref(), Some("https://example.org/a.png"));
    let account = json!({"address":addr(1)});
    let device = json!({});
    let pair = |n| {
        (
            Order {
                product: Product::Stars(n),
                target: "fixture",
                recipient: "opaque",
                account: &account,
                device: &device,
                show_sender: false,
            },
            Expected {
                sender: addr(1),
                principal: 1,
                messages: vec![],
                balance: 50,
                gas_reserve: 2,
                max_messages: 4,
            },
        )
    };
    assert!(p
        .prepare_batch(vec![pair(50), pair(1)], 4, 50, 2, 1)
        .is_err());
    assert_eq!(f.0.get(), 1);
}
