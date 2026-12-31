use fragment_api::{client::Client, journal::*, wallet::Reservations, Error, Result, Transport};
use serde_json::{json, Value};
struct State(&'static str);
impl Transport for State {
    fn get(&self, _: &str) -> Result<String> {
        panic!()
    }
    fn api(&self, _: &str, method: &str, _: &[(&str, String)]) -> Result<Value> {
        assert_eq!(method, "updateStarsBuyState");
        Ok(json!({"mode":"done","need_update":false,"req_id":self.0}))
    }
}
#[test]
fn restart_and_correlated_recovery() {
    let dir = std::env::temp_dir().join(format!(
        "fragment-journal-{}-{}",
        std::process::id(),
        std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos()
    ));
    std::fs::create_dir(&dir).unwrap();
    Journal::open(&dir).unwrap().claim("a").unwrap();
    let mut journal = Journal::open(&dir).unwrap();
    assert_eq!(journal.claim("a"), Err(Error::Duplicate));
    journal.claim("b").unwrap();
    assert_eq!(journal.list_payments().unwrap().len(), 2);
    assert_eq!(
        journal.reconcile_payment(
            &Client(&State("b")),
            "a",
            "/stars/buy",
            "updateStarsBuyState"
        ),
        Err(Error::Mismatch)
    );
    assert!(journal
        .reconcile_payment(
            &Client(&State("a")),
            "a",
            "/stars/buy",
            "updateStarsBuyState"
        )
        .unwrap());
    assert!(journal
        .resolve_payment("a", Outcome::NotBroadcast, "fixture")
        .is_err());
    journal
        .resolve_payment("b", Outcome::NotBroadcast, "fixture")
        .unwrap();
    assert!(!journal
        .reconcile_payment(
            &Client(&State("b")),
            "b",
            "/stars/buy",
            "updateStarsBuyState"
        )
        .unwrap());
    std::fs::remove_dir_all(dir).unwrap();
}
