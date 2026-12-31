//! Contract and parity tests for Fragment marketplace models, HTML parsers,
//! and `CatalogClient` over a mock `Transport`.
//!
//! Covers parity with pinned Python v14.7.0 (`FragmentAPI/tests/test_parsers.py`,
//! `test_pagination.py`, and marketplace cases in `test_client.py`).

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};

use serde_json::{json, Value};

use fragment_api::catalog::{
    parse_assign_accounts, parse_auction_info, parse_auction_rows, parse_bid_history,
    parse_gift_attributes, parse_gift_filters, parse_gift_issued, parse_gift_items,
    parse_item_status, parse_listing_offset, parse_my_assets, parse_my_bids, parse_offer_history,
    parse_owner_history, parse_page_response, parse_premium_history, parse_premium_options,
    parse_profile, parse_sessions, parse_sold_owner, parse_stars_history, parse_stars_packages,
    parse_stars_price_from_html, parse_topup_history, CatalogClient,
};
use fragment_api::models::{
    AssetCategory, GiftSearchQuery, GiftView, HistorySort, ItemType, ListingFilter, ListingSort,
    SearchQuery,
};
use fragment_api::{Error, Result, Transport};

#[derive(Debug, Clone, PartialEq, Eq)]
enum CallRecord {
    Get(String),
    Api {
        page: String,
        method: String,
        fields: Vec<(String, String)>,
    },
}

struct MockTransport {
    gets: RefCell<VecDeque<Result<String>>>,
    apis: RefCell<VecDeque<Result<Value>>>,
    calls: RefCell<Vec<CallRecord>>,
}

impl MockTransport {
    fn new(gets: Vec<Result<String>>, apis: Vec<Result<Value>>) -> Self {
        Self {
            gets: RefCell::new(gets.into()),
            apis: RefCell::new(apis.into()),
            calls: RefCell::new(Vec::new()),
        }
    }

    fn calls(&self) -> Vec<CallRecord> {
        self.calls.borrow().clone()
    }
}

impl Transport for MockTransport {
    fn get(&self, path: &str) -> Result<String> {
        self.calls
            .borrow_mut()
            .push(CallRecord::Get(path.to_string()));
        self.gets
            .borrow_mut()
            .pop_front()
            .expect("unexpected Transport::get call")
    }

    fn api(&self, page: &str, method: &str, fields: &[(&str, String)]) -> Result<Value> {
        self.calls.borrow_mut().push(CallRecord::Api {
            page: page.to_string(),
            method: method.to_string(),
            fields: fields
                .iter()
                .map(|(k, v)| ((*k).to_string(), v.clone()))
                .collect(),
        });
        self.apis
            .borrow_mut()
            .pop_front()
            .expect("unexpected Transport::api call")
    }
}

// ---------------------------------------------------------------------------
// HTML parser parity tests (matching FragmentAPI/tests/test_parsers.py)
// ---------------------------------------------------------------------------

#[test]
fn wide_status_preferred_and_precision_preserved() {
    let html = r#"
    <a class="tm-grid-item" href="/gift/test-1">
      <span class="item-name">Test</span>
      <span class="item-num">1</span>
      <div class="tm-grid-item-status">
        <span class="narrow-only">Auction</span>
        <span class="wide-only">On auction</span>
      </div>
      <div class="tm-grid-item-value icon-ton">1.123456789</div>
    </a>
    <div data-next-offset="25"></div>
    "#;
    let (items, cursor) = parse_gift_items(html);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].slug, "gift/test-1");
    assert_eq!(items[0].status.as_deref(), Some("On auction"));
    assert_eq!(items[0].price.as_deref(), Some("1.123456789"));
    assert_eq!(items[0].name, "Test #1");
    assert_eq!(cursor, Some(25));
}

#[test]
fn listing_cursor_from_pagination_fragment() {
    assert_eq!(
        parse_listing_offset(r#"<a data-next-offset="123456">More</a>"#, "").as_deref(),
        Some("123456")
    );
}

#[test]
fn bare_auction_row_preserved() {
    let html = r#"
    <tr class="tm-row-selectable">
      <td><a href="/username/example?ref=test">
        <div class="tm-value">example</div>
      </a></td>
      <td><div class="tm-value">On auction</div></td>
      <td><div class="icon-ton">1,234.123456789</div></td>
    </tr>
    "#;
    let items = parse_auction_rows(html, &["username", "number"]);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].slug, "username/example");
    assert_eq!(items[0].status.as_deref(), Some("On auction"));
    assert_eq!(items[0].price.as_deref(), Some("1234.123456789"));
}

#[test]
fn auction_row_rejects_foreign_host_and_formats_two_decimals() {
    let html = r#"
    <tr class="tm-row-selectable">
      <td><a href="https://evil.example/username/bad"><div class="tm-value">bad</div></a></td>
      <td><div class="icon-ton">10</div></td>
    </tr>
    <tr class="tm-row-selectable">
      <td><a href="/number/88812345678"><div class="tm-value">+888 1234 5678</div></a></td>
      <td><div class="tm-status-avail">For sale</div></td>
      <td><div class="icon-ton">50</div></td>
      <td><time datetime="2026-01-02T03:04:05Z"></time></td>
    </tr>
    "#;
    let items = parse_auction_rows(html, &["username", "number"]);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].slug, "number/88812345678");
    assert_eq!(items[0].status.as_deref(), Some("For sale"));
    assert_eq!(items[0].price.as_deref(), Some("50.00"));
    assert_eq!(items[0].date.as_deref(), Some("2026-01-02T03:04:05Z"));
}

#[test]
fn nested_decimal_spans_keep_full_precision() {
    let html = r#"
    <span class="icon-ton">1,234<span>.000000001</span></span>
    <span>&#036;5.25</span>
    "#;
    assert_eq!(
        parse_stars_price_from_html(html),
        (Some("1234.000000001".to_string()), Some("5.25".to_string()))
    );
}

#[test]
fn horizontal_auction_headers_and_buy_now_button() {
    let html = r#"
    <table>
      <thead><tr>
        <th>Highest Bid</th><th>Bid Step</th><th>Minimum Bid</th>
      </tr></thead>
      <tbody><tr>
        <td><div class="icon-ton">100</div></td>
        <td><div class="icon-ton">5</div></td>
        <td><div class="icon-ton">105</div></td>
      </tr></tbody>
    </table>
    <button data-bid-amount="999">Bid</button>
    <button class="js-buy-now-btn" data-bid-amount="200">Buy</button>
    "#;
    let result = parse_auction_info(html);
    assert_eq!(result.highest_bid.as_deref(), Some("100"));
    assert_eq!(result.bid_step.as_deref(), Some("5"));
    assert_eq!(result.minimum_bid.as_deref(), Some("105"));
    assert_eq!(result.buy_now_price.as_deref(), Some("200"));
}

#[test]
fn history_does_not_supply_summary_prices() {
    let html = r#"
    <section><h3>Bid History</h3><table><tr>
      <td><div class="table-cell-value tm-value icon-before icon-ton">999</div></td>
    </tr></table></section>
    "#;
    let result = parse_auction_info(html);
    assert_eq!(result.highest_bid, None);
}

#[test]
fn transferred_owner_history_and_gram_explorer() {
    let html = r#"
    <div class="tm-section-bid-info"><a class="tm-wallet"
      href="https://gram.org/address/EQOWNER?tab=transactions">UQ...owner</a></div>
    <section><h3>Ownership History (2)</h3><table><tbody>
      <tr>
        <td><div class="table-cell-value tm-value">Transferred</div></td>
        <td><a href="https://gram.org/address/EQBUYER">Buyer</a></td>
      </tr>
      <tr>
        <td><div class="table-cell-value tm-value">Transferred</div></td>
        <td><a href="https://tonviewer.com/UQOWNER?tab=transactions">Wallet</a></td>
      </tr>
    </tbody></table>
    <a class="js-load-more-owners" data-next-offset="42">More</a>
    </section>
    "#;
    assert_eq!(parse_sold_owner(html).as_deref(), Some("EQOWNER"));
    let (owners, cursor) = parse_owner_history(html);
    assert_eq!(owners.len(), 2);
    assert_eq!(owners[0].price.as_deref(), Some("Transferred"));
    assert_eq!(owners[0].wallet.as_deref(), Some("EQBUYER"));
    assert_eq!(owners[1].wallet.as_deref(), Some("UQOWNER"));
    assert_eq!(cursor.as_deref(), Some("42"));
}

#[test]
fn unrelated_explorer_links_are_not_owners() {
    let html = r#"<div class="tm-section-bid-info">
      <a href="https://gram.org/transaction/hash">Transaction</a>
      <a href="https://gram.org.evil.test/address/WRONG">Other site</a>
    </div>"#;
    assert_eq!(parse_sold_owner(html), None);
}

#[test]
fn bid_and_offer_history_sections_isolated() {
    let html = r#"
    <section><h3>Bid History</h3><table><tbody>
      <tr>
        <td><div class="icon-ton">1,000.5</div></td>
        <td><time datetime="2026-01-01T00:00:00Z"></time></td>
        <td><a href="https://gram.org/address/EQBIDDER">Bidder</a></td>
      </tr>
    </tbody></table><a class="js-load-more-orders" data-next-offset="bid-2">More</a></section>
    <section><h3>Latest Offers</h3><table><tbody>
      <tr>
        <td><div class="icon-ton">750</div></td>
        <td><time datetime="2026-01-02T00:00:00Z"></time></td>
        <td><a href="https://tonviewer.com/UQOFFER">Offer</a></td>
      </tr>
    </tbody></table><a class="js-load-more-offers" data-next-offset="off-2">More</a></section>
    "#;
    let (bids, bid_cursor) = parse_bid_history(html);
    assert_eq!(bids.len(), 1);
    assert_eq!(bids[0].price.as_deref(), Some("1000.5"));
    assert_eq!(bids[0].wallet.as_deref(), Some("EQBIDDER"));
    assert_eq!(bid_cursor.as_deref(), Some("bid-2"));

    let (offers, offer_cursor) = parse_offer_history(html);
    assert_eq!(offers.len(), 1);
    assert_eq!(offers[0].price.as_deref(), Some("750"));
    assert_eq!(offers[0].wallet.as_deref(), Some("UQOFFER"));
    assert_eq!(offer_cursor.as_deref(), Some("off-2"));
}

#[test]
fn rarity_not_part_of_attribute_value_and_issued_parsed() {
    let html = r#"
    <tr>
      <td><div class="table-cell">Model</div></td>
      <td><div class="table-cell-value tm-value">
        Emerald<span class="tm-rarity">2.5%</span>
      </div></td>
    </tr>
    <tr>
      <td><div class="table-cell">Owner</div></td>
      <td><div class="table-cell-value tm-value">Someone</div></td>
    </tr>
    <tr>
      <td><div class="table-cell">Issued</div></td>
      <td><div class="table-cell-value">1,000 / 5,000</div></td>
    </tr>
    <tr>
      <td><div class="table-cell">Price</div></td>
      <td><div class="table-cell-value"><span class="icon-ton">12</span></div></td>
    </tr>
    "#;
    let attrs = parse_gift_attributes(html);
    assert_eq!(attrs.len(), 1);
    assert_eq!(attrs[0].name, "Model");
    assert_eq!(attrs[0].value, "Emerald");
    assert_eq!(attrs[0].rarity.as_deref(), Some("2.5%"));
    assert_eq!(parse_gift_issued(html).as_deref(), Some("1,000 / 5,000"));
}

#[test]
fn duplicate_filters_merge_metadata() {
    let html = r#"
    <a class="js-choose-collection-item" data-value="test" data-keywords="Test">
      <span class="tm-main-filters-count">10</span>
      <img src="https://example.com/test.png">
    </a>
    <a class="js-choose-collection-item" data-value="test">
      <span class="tm-popup-filters-desc">20 items</span>
    </a>
    <div class="js-attribute" data-field="attr[Model]">
      <span class="tm-main-filters-name">Model</span>
      <span class="tm-main-filters-count js-filter-cnt">2</span>
      <a class="js-attribute-item" data-value="a" data-keywords="Alpha">
        <span class="tm-main-filters-count">10</span>
        <img src="https://example.com/a.png">
      </a>
    </div>
    <div class="js-attribute" data-field="attr[Model]">
      <a class="js-attribute-item" data-value="a">
        <span class="tm-main-filters-count">12</span>
      </a>
      <a class="js-attribute-item" data-value="b" data-keywords="Beta">
        <span class="tm-main-filters-count">3</span>
      </a>
    </div>
    "#;
    let (collections, categories) = parse_gift_filters(html);
    assert_eq!(collections.len(), 1);
    assert_eq!(collections[0].count, 20);
    assert_eq!(
        collections[0].image_url.as_deref(),
        Some("https://example.com/test.png")
    );
    assert_eq!(categories.len(), 1);
    assert_eq!(categories[0].total_count, 2);
    assert_eq!(categories[0].items.len(), 2);
    assert_eq!(categories[0].items[0].name, "Alpha");
    assert_eq!(categories[0].items[0].count, 12);
    assert_eq!(
        categories[0].items[0].image_url.as_deref(),
        Some("https://example.com/a.png")
    );
    assert_eq!(categories[0].items[1].name, "Beta");
}

#[test]
fn requested_account_tab_count_and_zero_count() {
    let bids_html = r#"
    <a href="/my/bids"><span>12</span></a>
    <a href="/my/bids?type=gifts"><span>1,234</span></a>
    <table><tr class="tm-row-selectable">
      <td><a href="/gift/test-1"><div class="tm-value">Test</div></a></td>
      <td><div class="icon-ton">5</div></td>
      <td><div class="tm-status-avail">Winning</div></td>
    </tr></table>
    "#;
    let (rows, total) = parse_my_bids(bids_html, AssetCategory::Gifts);
    assert_eq!(total, 1234);
    assert_eq!(rows[0].slug, "gift/test-1");
    assert_eq!(rows[0].status, "Winning");
    assert_eq!(rows[0].bid, 5.0);

    let assets_html = r#"
    <a href="/my/usernames"><span>0</span></a>
    <table><tr class="tm-row-selectable" data-assigned-to="123">
      <td><a href="/username/test"><div class="tm-value">test</div></a></td>
    </tr></table>
    "#;
    let (assets, asset_total) = parse_my_assets(assets_html, AssetCategory::Usernames, None);
    assert_eq!(asset_total, 0);
    assert_eq!(assets[0].name, "@test");
    assert_eq!(assets[0].assigned_to.as_deref(), Some("123"));
}

#[test]
fn assign_accounts_parses_disable_option() {
    let html = r#"
    <div class="js-assign-popup">
      <label class="tm-assign-account-item">
        <input type="radio" value="u1">
        <div class="tm-assign-account-name">Alice</div>
        <div class="tm-assign-account-desc">Telegram Account</div>
        <img src="https://example.com/a.jpg">
      </label>
      <div>Don’t display on Telegram</div>
    </div>
    "#;
    let (accounts, can_disable) = parse_assign_accounts(html);
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].id, "u1");
    assert_eq!(accounts[0].name, "Alice");
    assert!(can_disable);
}

#[test]
fn profile_wallet_scoped_and_current_header() {
    let html = r#"
    <div class="tm-menu-account-address"><span class="tm-wallet"><span
      class="head">UQabc</span><span class="middle"></span><span class="tail">xyz</span></span></div>
    <div class="tm-menu-tg-account">
      <div class="tm-menu-tg-account-name">Alice</div>
      <div class="tm-menu-tg-account-desc">Telegram Account</div>
      <span class="tm-menu-tg-account-photo"><img src="https://example.com/alice.jpg"></span>
    </div>
    <main><span class="tm-wallet">WRONG</span><span class="tm-badge-verified">Verified</span></main>
    <script>
      other({"address":"WRONG"});
      Wallet.init({"address":"0:123","nested":{"a":1}});
    </script>
    "#;
    let profile = parse_profile(html);
    assert_eq!(profile.name, "Alice");
    assert_eq!(profile.username, "");
    assert_eq!(
        profile.photo_url.as_deref(),
        Some("https://example.com/alice.jpg")
    );
    assert_eq!(profile.wallet_address.as_deref(), Some("0:123"));
    assert_eq!(profile.wallet_label.as_deref(), Some("UQabcxyz"));
    assert!(!profile.identity_verified);
    assert!(!profile.wallet_verified);

    let logged_out =
        parse_profile(r#"<img src="gift.png"><script>Wallet.init({"address":false});</script>"#);
    assert_eq!(logged_out.name, "");
    assert_eq!(logged_out.photo_url, None);
    assert_eq!(logged_out.wallet_address, None);
    assert_eq!(logged_out.wallet_label, None);
}

#[test]
fn session_location_and_current_date() {
    let html = r#"
    <tr data-session-id="s1">
      <td>
        <div class="table-cell-value tm-value">Browser</div>
        <span class="table-cell-desc-col">now</span>
        <span class="table-cell-desc-col">Berlin, Germany</span>
        <span class="tm-status-avail">Current session</span>
      </td>
    </tr>
    "#;
    let rows = parse_sessions(html);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].session_id, "s1");
    assert_eq!(rows[0].location, "Berlin, Germany");
    assert_eq!(rows[0].date.as_deref(), Some("now"));
    assert!(rows[0].is_current);
}

#[test]
fn stars_premium_and_topup_parsers() {
    let stars_pkg_html = r#"
    <label>
      <input type="radio" name="stars" value="100">
      <span class="icon-ton">0.55<span>001</span></span>
      <span class="icon-usd">$1.50</span>
    </label>
    "#;
    let pkgs = parse_stars_packages(stars_pkg_html);
    assert_eq!(pkgs.len(), 1);
    assert_eq!(pkgs[0].stars, 100);
    assert_eq!(pkgs[0].gram_price, "0.55001");
    assert_eq!(pkgs[0].usd_price, "1.50");

    let premium_opt_html = r#"
    <label>
      <input type="radio" name="months" value="12">
      <span class="tm-radio-label">1 year<span class="tm-radio-label-badge">-25%</span></span>
      <span class="icon-ton">10.5</span>
      <span class="icon-usd">$29.99</span>
    </label>
    "#;
    let opts = parse_premium_options(premium_opt_html);
    assert_eq!(opts.len(), 1);
    assert_eq!(opts[0].months, 12);
    assert_eq!(opts[0].label, "1 year");
    assert_eq!(opts[0].discount.as_deref(), Some("-25%"));

    let topup = parse_topup_history(
        r#"<tr><td><a href="https://t.me/example">@example</a></td><td><span class="icon-ton">10.00</span></td></tr>"#,
    );
    assert_eq!(topup.len(), 1);
    assert_eq!(topup[0].recipient, "example");
    assert_eq!(topup[0].amount, 10);

    let stars_hist = parse_stars_history(
        r#"<tr><td class="tm-inline-nowrap">@alice</td><td class="tm-value tm-nowrap">500.00</td><td class="icon-ton">2.5</td></tr>"#,
    );
    assert_eq!(stars_hist.len(), 1);
    assert_eq!(stars_hist[0].stars, 500);
    assert_eq!(stars_hist[0].price_ton(), "2.5");

    let prem_hist = parse_premium_history(
        r#"<tr><td class="tm-inline-nowrap">@bob</td><td class="tm-nowrap">3 months</td><td class="icon-ton">4.00</td></tr>"#,
    );
    assert_eq!(prem_hist.len(), 1);
    assert_eq!(prem_hist[0].duration, "3 months");
}

#[test]
fn page_response_supports_ajax_json_and_full_html_ajinit() {
    let (html, state) = parse_page_response(
        r#"{"h":"<div class=\"tm-section-header-status-avail\">Available</div>","s":{"tonRate":3.5}}"#,
    )
    .unwrap();
    assert_eq!(parse_item_status(&html), "Available");
    assert_eq!(state["tonRate"].as_f64(), Some(3.5));

    let full =
        r#"<html><script>ajInit({"state":{"username":"alice","tonRate":4.2}});</script></html>"#;
    let (_, full_state) = parse_page_response(full).unwrap();
    assert_eq!(full_state["username"].as_str(), Some("alice"));
    assert_eq!(full_state["tonRate"].as_f64(), Some(4.2));
}

// ---------------------------------------------------------------------------
// CatalogClient contract tests over MockTransport
// ---------------------------------------------------------------------------

#[test]
fn search_usernames_and_numbers_use_expected_paths_and_fields() {
    let transport = MockTransport::new(
        vec![],
        vec![
            Ok(json!({
                "html": r#"<tr class="tm-row-selectable"><td><a href="/username/demo"><div class="tm-value">demo</div></a></td><td><div class="icon-ton">12</div></td></tr><a data-next-offset="cur-1">More</a>"#,
            })),
            Ok(json!({
                "body": r#"<tr class="tm-row-selectable"><td><a href="/number/8880001"><div class="tm-value">+888 0001</div></a></td><td><div class="icon-ton">99.123</div></td></tr>"#,
                "foot": r#"<a data-next-offset="num-2">More</a>"#,
            })),
        ],
    );
    let client = CatalogClient::new(&transport);
    let users = client
        .search_usernames(&SearchQuery {
            query: "demo".to_string(),
            sort: Some(ListingSort::PriceAsc),
            filter: Some(ListingFilter::Sale),
            offset_id: None,
        })
        .unwrap();
    assert_eq!(users.items.len(), 1);
    assert_eq!(users.items[0].slug, "username/demo");
    assert_eq!(users.items[0].price.as_deref(), Some("12.00"));
    assert_eq!(users.next_offset_id.as_deref(), Some("cur-1"));

    let nums = client
        .search_numbers(&SearchQuery {
            query: "888".to_string(),
            sort: None,
            filter: None,
            offset_id: Some("prev".to_string()),
        })
        .unwrap();
    assert_eq!(nums.items[0].slug, "number/8880001");
    assert_eq!(nums.items[0].price.as_deref(), Some("99.123"));
    assert_eq!(nums.next_offset_id.as_deref(), Some("num-2"));

    assert_eq!(
        transport.calls(),
        vec![
            CallRecord::Api {
                page: "/".to_string(),
                method: "searchAuctions".to_string(),
                fields: vec![
                    ("type".to_string(), "usernames".to_string()),
                    ("query".to_string(), "demo".to_string()),
                    ("sort".to_string(), "price_asc".to_string()),
                    ("filter".to_string(), "sale".to_string()),
                ],
            },
            CallRecord::Api {
                page: "/numbers".to_string(),
                method: "searchAuctions".to_string(),
                fields: vec![
                    ("type".to_string(), "numbers".to_string()),
                    ("query".to_string(), "888".to_string()),
                    ("offset_id".to_string(), "prev".to_string()),
                ],
            },
        ]
    );
}

#[test]
fn gift_search_encodes_traits_uses_api_cursor_and_rejects_bad_attr() {
    let row = r#"<tr class="tm-row-selectable"><td><a href="/gift/example-1?view=list"><div class="tm-value">Example #1</div></a></td><td><div class="tm-value icon-ton">1.123456789</div></td></tr>"#;
    let transport = MockTransport::new(
        vec![],
        vec![Ok(json!({ "html": row, "next_offset_id": "44" }))],
    );
    let client = CatalogClient::new(&transport);
    let mut attr = BTreeMap::new();
    attr.insert("model".to_string(), vec!["Emerald".to_string()]);
    let res = client
        .search_gifts(&GiftSearchQuery {
            query: "".to_string(),
            collection: Some("sample".to_string()),
            sort: Some(ListingSort::PriceDesc),
            filter: Some(ListingFilter::Auction),
            view: Some(GiftView::List),
            attr,
            offset: Some(10),
        })
        .unwrap();
    assert_eq!(res.next_offset, Some(44));
    assert_eq!(res.items[0].slug, "gift/example-1");
    assert_eq!(res.items[0].price.as_deref(), Some("1.123456789"));

    let bad_attr = BTreeMap::from([("Invalid".to_string(), vec!["x".to_string()])]);
    let err = client
        .search_gifts(&GiftSearchQuery {
            attr: bad_attr,
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(err, Error::Invalid);
}

#[test]
fn collect_gifts_retains_filters_stops_at_limit_and_guards_loops() {
    let page1 = json!({
        "html": r#"<a class="tm-grid-item" href="/gift/one-1"><span class="item-name">One #1</span></a>"#,
        "next_offset_id": 10,
    });
    let page2 = json!({
        "html": r#"<a class="tm-grid-item" href="/gift/two-2"><span class="item-name">Two #2</span></a><a class="tm-grid-item" href="/gift/three-3"><span class="item-name">Three #3</span></a>"#,
        "next_offset_id": 20,
    });
    let transport = MockTransport::new(vec![], vec![Ok(page1), Ok(page2)]);
    let client = CatalogClient::new(&transport);
    let query = GiftSearchQuery {
        collection: Some("sample".to_string()),
        view: Some(GiftView::List),
        attr: BTreeMap::from([("Model".to_string(), vec!["Test".to_string()])]),
        ..Default::default()
    };
    let items = client.collect_gifts(&query, Some(2)).unwrap();
    let slugs: Vec<&str> = items.iter().map(|i| i.slug.as_str()).collect();
    assert_eq!(slugs, vec!["gift/one-1", "gift/two-2"]);

    // Repeated cursor guard returns Error::Duplicate.
    let loop_transport = MockTransport::new(
        vec![],
        vec![
            Ok(json!({ "html": "", "next_offset_id": "more" })),
            Ok(json!({ "html": "", "next_offset_id": "more" })),
        ],
    );
    let loop_client = CatalogClient::new(&loop_transport);
    assert_eq!(
        loop_client.collect_usernames(&SearchQuery::default(), Some(0)),
        Ok(vec![])
    );
    assert_eq!(
        loop_client.collect_numbers(&SearchQuery::default(), None),
        Err(Error::Duplicate)
    );
}

#[test]
fn item_details_for_username_number_and_gift() {
    let gift_page = json!({
        "h": r#"
        <div class="tm-section-header-status-avail">On auction</div>
        <time class="tm-countdown-timer" datetime="2026-12-31T23:59:59Z"></time>
        <img src="https://nft.fragment.com/gift/sample-1.webp">
        <source srcset="https://nft.fragment.com/gift/sample-1.tgs 1x">
        <table>
          <tr><td><div class="table-cell">Model</div></td><td><div class="table-cell-value tm-value">Ruby<span class="tm-rarity">1.5%</span></div></td></tr>
          <tr><td><div class="table-cell">Issued</div></td><td><div class="table-cell-value">10 / 100</div></td></tr>
        </table>
        <p>Purchased on <time datetime="2025-05-01T12:00:00Z"></time></p>
        "#,
        "s": { "username": "sample-1", "itemTitle": "Sample #1", "tonRate": 2.5 }
    });
    let num_page = json!({
        "h": r#"<div class="tm-section-header-status-sold tm-status-restricted">Sold</div>"#,
        "s": { "username": "88812345678", "itemTitle": "+888 1234 5678", "tonRate": 3.0 }
    });
    let user_page = json!({
        "h": r#"<div class="tm-section-header-status-avail">Available</div>"#,
        "s": { "username": "alice", "tonRate": 4.0 }
    });
    let transport = MockTransport::new(
        vec![
            Ok(user_page.to_string()),
            Ok(num_page.to_string()),
            Ok(gift_page.to_string()),
        ],
        vec![],
    );
    let client = CatalogClient::new(&transport);

    let user = client.get_username_info("@alice").unwrap();
    assert_eq!(user.username, "alice");
    assert_eq!(user.item.item_type, ItemType::Username);
    assert_eq!(user.item.ton_rate(), 4.0);

    let num = client.get_number_info("+888 1234-5678").unwrap();
    assert_eq!(num.number, "88812345678");
    assert_eq!(num.display_number, "+888 1234 5678");
    assert!(num.restricted);

    let gift = client.get_gift_info("sample-1").unwrap();
    assert_eq!(gift.slug, "sample-1");
    assert_eq!(gift.name, "Sample #1");
    assert_eq!(
        gift.image_url.as_deref(),
        Some("https://nft.fragment.com/gift/sample-1.webp")
    );
    assert_eq!(
        gift.sticker_url.as_deref(),
        Some("https://nft.fragment.com/gift/sample-1.tgs")
    );
    assert_eq!(gift.attributes.len(), 1);
    assert_eq!(gift.attributes[0].value, "Ruby");
    assert_eq!(gift.issued.as_deref(), Some("10 / 100"));
    assert_eq!(
        gift.item.auction_end.as_deref(),
        Some("2026-12-31T23:59:59Z")
    );
    assert_eq!(
        gift.item.purchased_date.as_deref(),
        Some("2025-05-01T12:00:00Z")
    );
}

#[test]
fn owned_assets_use_numeric_type_deduplicate_and_guard_repeated_cursor() {
    let first = r#"<tr class="tm-row-selectable"><td><a href="/gift/example-1"><span class="tm-value">Example #1</span></a></td></tr>"#;
    let second = r#"<tr class="tm-row-selectable"><td><a href="/gift/example-2"><span class="tm-value">Example #2</span></a></td></tr>"#;

    let transport = MockTransport::new(
        vec![Ok(json!({ "h": "", "s": { "tonRate": 2 } }).to_string())],
        vec![
            Ok(json!({ "items": [{ "html": first }], "next_offset_id": "opaque" })),
            Ok(
                json!({ "items": [{ "html": first }, { "html": second }], "next_offset_id": false }),
            ),
        ],
    );
    let client = CatalogClient::new(&transport);
    let assets = client.get_my_assets(AssetCategory::Gifts).unwrap();
    let slugs: Vec<&str> = assets.items.iter().map(|i| i.slug.as_str()).collect();
    assert_eq!(slugs, vec!["gift/example-1", "gift/example-2"]);
    assert_eq!(assets.total_count, 2);
    assert_eq!(assets.ton_rate(), 2.0);
    assert_eq!(
        transport.calls(),
        vec![
            CallRecord::Get("/my/assets".to_string()),
            CallRecord::Api {
                page: "/my/assets".to_string(),
                method: "getAssetsList".to_string(),
                fields: vec![
                    ("type".to_string(), "5".to_string()),
                    ("offset_id".to_string(), "0".to_string()),
                ],
            },
            CallRecord::Api {
                page: "/my/assets".to_string(),
                method: "getAssetsList".to_string(),
                fields: vec![
                    ("type".to_string(), "5".to_string()),
                    ("offset_id".to_string(), "opaque".to_string()),
                ],
            },
        ]
    );

    let loop_transport = MockTransport::new(
        vec![Ok(json!({ "h": "" }).to_string())],
        vec![
            Ok(json!({ "items": [], "next_offset_id": "opaque" })),
            Ok(json!({ "items": [], "next_offset_id": "opaque" })),
        ],
    );
    let loop_client = CatalogClient::new(&loop_transport);
    assert_eq!(
        loop_client.get_my_assets(AssetCategory::Usernames),
        Err(Error::Duplicate)
    );
}

#[test]
fn account_history_and_bids_follow_partial_pages() {
    let bid_row = |name: &str| {
        format!(
            r#"<tr class="tm-row-selectable"><td><a href="/username/{name}">{name}</a></td><td class="icon-ton">10</td></tr>"#
        )
    };
    let prem_row = |name: &str| {
        format!(
            r#"<tr><td class="tm-inline-nowrap">@{name}</td><td class="tm-nowrap">3 months</td><td class="icon-ton">10</td></tr>"#
        )
    };

    let bids_first = format!(
        r#"<table><tbody>{}</tbody><tfoot><tr><td><a class="js-load-more-bids" data-next-offset="more">More</a></td></tr></tfoot></table>"#,
        bid_row("first")
    );
    let prem_first = format!(
        r#"<table><tbody>{}</tbody><tfoot><tr><td><a class="js-load-more-rows" data-next-offset="more">More</a></td></tr></tfoot></table>"#,
        prem_row("first")
    );

    let transport = MockTransport::new(
        vec![
            Ok(json!({ "h": bids_first, "s": { "type": "tab", "tonRate": 2 } }).to_string()),
            Ok(json!({ "h": prem_first, "s": { "type": "tab" } }).to_string()),
        ],
        vec![
            Ok(json!({ "body": bid_row("second"), "foot": "" })),
            Ok(json!({ "body": prem_row("second"), "foot": "" })),
        ],
    );
    let client = CatalogClient::new(&transport);
    let bids = client
        .get_my_bids(AssetCategory::Usernames, HistorySort::Desc)
        .unwrap();
    let bid_slugs: Vec<&str> = bids.items.iter().map(|b| b.slug.as_str()).collect();
    assert_eq!(bid_slugs, vec!["username/first", "username/second"]);
    assert_eq!(bids.total_count, 2);
    assert_eq!(bids.ton_rate(), 2.0);

    let prem = client.get_premium_history(HistorySort::Desc).unwrap();
    let recipients: Vec<&str> = prem.iter().map(|p| p.recipient.as_str()).collect();
    assert_eq!(recipients, vec!["first", "second"]);
}

#[test]
fn history_pages_subscriptions_quotes_and_error_mapping() {
    let transport = MockTransport::new(
        vec![],
        vec![
            Ok(json!({
                "body": r#"<tr><td><div class="icon-ton">42</div></td><td><a href="https://gram.org/address/EQX">X</a></td></tr>"#,
                "foot": r#"<a class="js-load-more-orders" data-next-offset="ord-3">More</a>"#,
            })),
            Ok(json!({ "ok": true })),
            Ok(
                json!({ "cur_price": r#"<span class="icon-ton">0.7501</span><span class="icon-usd">$2.10</span>"# }),
            ),
            Ok(json!({ "need_ton": true })),
            Ok(json!({ "error": "Session expired" })),
        ],
    );
    let client = CatalogClient::new(&transport);

    let orders = client
        .get_orders_history_page(ItemType::Username, "alice", "ord-2")
        .unwrap();
    assert_eq!(orders.items.len(), 1);
    assert_eq!(orders.items[0].price.as_deref(), Some("42"));
    assert_eq!(orders.items[0].wallet.as_deref(), Some("EQX"));
    assert_eq!(orders.next_offset_id.as_deref(), Some("ord-3"));

    let sub = client
        .subscribe_to_item(ItemType::Gift, "sample-1")
        .unwrap();
    assert!(sub.ok && sub.subscribed);
    assert_eq!(sub.item_type, ItemType::Gift);

    let quote = client.get_stars_price(100).unwrap();
    assert_eq!(quote.stars, 100);
    assert_eq!(quote.ton_price(), "0.7501");
    assert_eq!(quote.usd_price, "2.10");

    assert_eq!(client.get_stars_price(10), Err(Error::Invalid));
    assert_eq!(client.get_username_info(""), Err(Error::Invalid));
    assert_eq!(
        client.unsubscribe_from_item(ItemType::Username, "alice"),
        Err(Error::Unauthorized)
    );
    assert_eq!(
        client.unsubscribe_from_item(ItemType::Username, "alice"),
        Err(Error::Unauthorized)
    );
}
