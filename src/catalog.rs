//! Fragment marketplace catalog client and `scraper`-based HTML parsers.
//!
//! Covers usernames, anonymous numbers, collectible gifts, filters, pagination,
//! bids, owned assets, assignment destinations, and read-only account/item history.
//! Intentionally excludes anonymous-number login-code retrieval.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::OnceLock;

use scraper::{ElementRef, Html, Node, Selector};
use serde_json::{Deserializer, Value};
use url::Url;

use crate::models::{
    AssetCategory, AssignAccountsResult, AuctionInfo, BidHistoryEntry, GiftAttribute,
    GiftAttributeCategory, GiftAttributeValue, GiftCollection, GiftFiltersInfo, GiftInfo,
    GiftSearchQuery, GiftsResult, HistoryPage, HistorySort, ItemInfo, ItemType, ListingItem,
    MyAsset, MyAssetsResult, MyBid, MyBidsResult, NumberInfo, NumbersResult, OfferHistoryEntry,
    OwnerHistoryEntry, PremiumPriceOption, PremiumPrices, PremiumTransaction, ProfileInfo,
    SearchQuery, SessionInfo, StarsPrice, StarsPrices, StarsTransaction, SubscriptionResult,
    TelegramAccount, TopupTransaction, UsernameInfo, UsernamesResult,
};
use crate::{Error, Result, Transport};

const FRAGMENT_ORIGIN: &str = "https://fragment.com";
const STARS_PURCHASE_MIN: u64 = 50;
const STARS_PURCHASE_MAX: u64 = 10_000_000;

fn sel(pattern: &'static str, slot: &'static OnceLock<Selector>) -> &'static Selector {
    slot.get_or_init(|| Selector::parse(pattern).expect("valid static CSS selector"))
}

// ---------------------------------------------------------------------------
// HTML fragment & text extraction helpers
// ---------------------------------------------------------------------------

fn contains_tag_ascii_ci(html: &str, tag: &str) -> bool {
    let bytes = html.as_bytes();
    let tag_bytes = tag.as_bytes();
    let mut i = 0;
    while i + 1 + tag_bytes.len() <= bytes.len() {
        if bytes[i] == b'<' {
            let start = i + 1;
            let end = start + tag_bytes.len();
            if bytes[start..end].eq_ignore_ascii_case(tag_bytes) {
                match bytes.get(end).copied() {
                    None => return true,
                    Some(b) if b.is_ascii_whitespace() || b == b'>' || b == b'/' => return true,
                    Some(_) => {}
                }
            }
        }
        i += 1;
    }
    false
}

/// Preserve table rows/cells that an HTML5 document parser would otherwise drop.
fn parse_html_fragment(html: &str) -> Html {
    if contains_tag_ascii_ci(html, "table") {
        return Html::parse_document(html);
    }
    if contains_tag_ascii_ci(html, "thead")
        || contains_tag_ascii_ci(html, "tbody")
        || contains_tag_ascii_ci(html, "tfoot")
        || contains_tag_ascii_ci(html, "tr")
    {
        return Html::parse_document(&format!("<table>{html}</table>"));
    }
    if contains_tag_ascii_ci(html, "td") || contains_tag_ascii_ci(html, "th") {
        return Html::parse_document(&format!("<table><tbody><tr>{html}</tr></tbody></table>"));
    }
    Html::parse_document(html)
}

fn is_space(ch: char) -> bool {
    ch.is_whitespace() || ch == '\u{00a0}' || ch == '\u{202f}'
}

fn normalize_words(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut pending_space = false;
    for ch in input.chars() {
        if is_space(ch) {
            if !out.is_empty() {
                pending_space = true;
            }
        } else {
            if pending_space {
                out.push(' ');
                pending_space = false;
            }
            out.push(ch);
        }
    }
    out
}

/// Extract concatenated text without inserting spaces between nested spans.
fn extract_text(el: ElementRef<'_>) -> String {
    el.text().collect::<String>().trim().to_string()
}

/// Extract text with normalized word separators.
fn extract_words(el: ElementRef<'_>) -> String {
    let mut raw = String::new();
    for piece in el.text() {
        if !raw.is_empty() {
            raw.push(' ');
        }
        raw.push_str(piece);
    }
    normalize_words(&raw)
}

fn collect_text_excluding(el: ElementRef<'_>, excluded: &Selector, words: bool, out: &mut String) {
    for child in el.children() {
        match child.value() {
            Node::Text(text) => {
                if words && !out.is_empty() {
                    out.push(' ');
                }
                out.push_str(text);
            }
            Node::Element(_) => {
                if let Some(child_el) = ElementRef::wrap(child) {
                    if !excluded.matches(&child_el) {
                        collect_text_excluding(child_el, excluded, words, out);
                    }
                }
            }
            _ => {}
        }
    }
}

fn extract_without(el: ElementRef<'_>, excluded: &Selector, words: bool) -> String {
    let mut raw = String::new();
    collect_text_excluding(el, excluded, words, &mut raw);
    if words {
        normalize_words(&raw)
    } else {
        raw.trim().to_string()
    }
}

fn extract_attr(el: ElementRef<'_>, name: &str) -> String {
    el.value()
        .attr(name)
        .map(str::trim)
        .unwrap_or("")
        .to_string()
}

fn first_match<'a>(root: ElementRef<'a>, selectors: &[&Selector]) -> Option<ElementRef<'a>> {
    for selector in selectors {
        if let Some(node) = root.select(selector).next() {
            return Some(node);
        }
    }
    None
}

fn extract_status(el: ElementRef<'_>) -> String {
    static WIDE: OnceLock<Selector> = OnceLock::new();
    if let Some(wide) = el.select(sel(".wide-only", &WIDE)).next() {
        let value = extract_words(wide);
        if !value.is_empty() {
            return value;
        }
    }
    extract_words(el)
}

// ---------------------------------------------------------------------------
// Numeric / price parsing helpers (exact decimal strings, no rounding)
// ---------------------------------------------------------------------------

fn clean_price(value: &str) -> String {
    value
        .chars()
        .filter(|&ch| ch != ',' && !is_space(ch))
        .collect::<String>()
        .trim()
        .to_string()
}

fn strip_currency_suffix(value: &str) -> &str {
    for suffix in ["TON", "GRAM", "USD"] {
        if value.len() >= suffix.len() {
            let split = value.len() - suffix.len();
            if value.is_char_boundary(split) && value[split..].eq_ignore_ascii_case(suffix) {
                return &value[..split];
            }
        }
    }
    value
}

fn is_plain_decimal(value: &str) -> bool {
    let body = value
        .strip_prefix('+')
        .or_else(|| value.strip_prefix('-'))
        .unwrap_or(value);
    if body.is_empty() {
        return false;
    }
    let mut parts = body.split('.');
    let int_part = parts.next().unwrap_or("");
    let frac_part = parts.next();
    if parts.next().is_some() {
        return false;
    }
    if !int_part.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    match frac_part {
        None => !int_part.is_empty(),
        Some(frac) => {
            frac.bytes().all(|b| b.is_ascii_digit()) && (!int_part.is_empty() || !frac.is_empty())
        }
    }
}

fn is_zero_decimal(value: &str) -> bool {
    let body = value
        .strip_prefix('+')
        .or_else(|| value.strip_prefix('-'))
        .unwrap_or(value);
    body.bytes().all(|b| b == b'0' || b == b'.')
}

/// Normalize plain nonnegative currency text and reject nonnumeric labels.
fn parse_numeric(value: &str) -> Option<String> {
    let cleaned = clean_price(value);
    let cleaned = cleaned.strip_prefix('$').unwrap_or(&cleaned);
    let cleaned = strip_currency_suffix(cleaned);
    if !is_plain_decimal(cleaned) {
        return None;
    }
    if cleaned.starts_with('-') && !is_zero_decimal(cleaned) {
        return None;
    }
    Some(cleaned.to_string())
}

/// Keep full price precision while retaining two-decimal listing formatting.
fn format_price(el: Option<ElementRef<'_>>) -> Option<String> {
    let raw = extract_text(el?);
    if let Some(numeric) = parse_numeric(&raw) {
        let unsigned = numeric.strip_prefix('+').unwrap_or(&numeric);
        let unsigned = if unsigned.starts_with('-') && is_zero_decimal(unsigned) {
            &unsigned[1..]
        } else {
            unsigned
        };
        let (int_raw, frac_raw) = match unsigned.split_once('.') {
            Some((i, f)) => (i, f),
            None => (unsigned, ""),
        };
        let int_trimmed = int_raw.trim_start_matches('0');
        let int_norm = if int_trimmed.is_empty() {
            "0"
        } else {
            int_trimmed
        };
        return if frac_raw.len() <= 2 {
            let mut padded = String::with_capacity(int_norm.len() + 3);
            padded.push_str(int_norm);
            padded.push('.');
            padded.push_str(frac_raw);
            while padded.len() < int_norm.len() + 3 {
                padded.push('0');
            }
            Some(padded)
        } else {
            Some(format!("{int_norm}.{frac_raw}"))
        };
    }
    let cleaned = clean_price(&raw);
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

/// Read a displayed integer, including comma and nonbreaking-space grouping.
fn parse_count(value: &str) -> u64 {
    let mut digits = String::new();
    let mut started = false;
    for ch in value.chars() {
        if ch.is_ascii_digit() {
            started = true;
            digits.push(ch);
        } else if started && (ch == ',' || is_space(ch)) {
            continue;
        } else if started {
            break;
        }
    }
    digits.parse::<u64>().unwrap_or(0)
}

/// Read an integral amount without turning a decimal point into extra digits.
fn parse_integer_amount(value: &str) -> u64 {
    let Some(normalized) = parse_numeric(value) else {
        return 0;
    };
    let unsigned = normalized
        .strip_prefix('+')
        .or_else(|| normalized.strip_prefix('-'))
        .unwrap_or(&normalized);
    let (int_part, frac_part) = match unsigned.split_once('.') {
        Some((i, f)) => (i, f),
        None => (unsigned, ""),
    };
    if !frac_part.bytes().all(|b| b == b'0') {
        return 0;
    }
    let trimmed = int_part.trim_start_matches('0');
    if trimmed.is_empty() {
        0
    } else {
        trimmed.parse::<u64>().unwrap_or(0)
    }
}

fn is_digits_and_separators(value: &str) -> bool {
    !value.is_empty()
        && value.bytes().any(|b| b.is_ascii_digit())
        && value
            .chars()
            .all(|ch| ch.is_ascii_digit() || ch == ',' || is_space(ch))
}

// ---------------------------------------------------------------------------
// URL, offset, date, image, and wallet helpers
// ---------------------------------------------------------------------------

fn extract_offset(root: ElementRef<'_>, selector: &Selector) -> Option<String> {
    for el in root.select(selector) {
        let value = extract_attr(el, "data-next-offset");
        if !value.is_empty() {
            return Some(value);
        }
    }
    None
}

fn extract_date(root: ElementRef<'_>) -> Option<String> {
    static TIME: OnceLock<Selector> = OnceLock::new();
    root.select(sel("time[datetime]", &TIME))
        .next()
        .and_then(|el| {
            let value = extract_attr(el, "datetime");
            if value.is_empty() {
                None
            } else {
                Some(value)
            }
        })
}

fn extract_image(root: ElementRef<'_>) -> Option<String> {
    static IMG_SRC: OnceLock<Selector> = OnceLock::new();
    static IMG_DATA_SRC: OnceLock<Selector> = OnceLock::new();
    static SRC_SRCSET: OnceLock<Selector> = OnceLock::new();
    static IMG_SRCSET: OnceLock<Selector> = OnceLock::new();

    let image = first_match(
        root,
        &[
            sel("img[src]", &IMG_SRC),
            sel("img[data-src]", &IMG_DATA_SRC),
        ],
    );
    let mut value = image
        .map(|el| {
            let src = extract_attr(el, "src");
            if src.is_empty() {
                extract_attr(el, "data-src")
            } else {
                src
            }
        })
        .unwrap_or_default();

    if value.is_empty() {
        if let Some(source) = first_match(
            root,
            &[
                sel("source[srcset]", &SRC_SRCSET),
                sel("img[srcset]", &IMG_SRCSET),
            ],
        ) {
            let srcset = extract_attr(source, "srcset");
            if let Some(first_entry) = srcset.split(',').next() {
                if let Some(url) = first_entry.split_whitespace().next() {
                    value = url.to_string();
                }
            }
        }
    }

    let cleaned = value.replace("\\/", "/");
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

fn parse_fragment_url(raw: &str) -> Option<Url> {
    let normalized = raw.replace("\\/", "/");
    let trimmed = normalized.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(url) = Url::parse(trimmed) {
        return Some(url);
    }
    Url::parse(FRAGMENT_ORIGIN).ok()?.join(trimmed).ok()
}

fn extract_asset_slug(href: &str, prefixes: &[&str]) -> Option<String> {
    let normalized = href.replace("\\/", "/");
    let trimmed = normalized.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parsed = parse_fragment_url(trimmed)?;
    // Allow relative paths (resolved against fragment.com) and explicit fragment.com URLs only.
    let host = parsed.host_str()?;
    if !host.eq_ignore_ascii_case("fragment.com") {
        return None;
    }
    let path = parsed.path().trim_matches('/');
    for prefix in prefixes {
        if let Some(rest) = path.strip_prefix(prefix).and_then(|s| s.strip_prefix('/')) {
            if !rest.is_empty() {
                return Some(path.to_string());
            }
        }
    }
    None
}

fn extract_asset_link<'a>(
    root: ElementRef<'a>,
    prefixes: &[&str],
) -> Option<(ElementRef<'a>, String)> {
    static LINK: OnceLock<Selector> = OnceLock::new();
    for link in root.select(sel("a[href]", &LINK)) {
        if let Some(slug) = extract_asset_slug(&extract_attr(link, "href"), prefixes) {
            return Some((link, slug));
        }
    }
    None
}

fn extract_wallet_address(root: ElementRef<'_>) -> Option<String> {
    static LINK: OnceLock<Selector> = OnceLock::new();
    for link in root.select(sel("a[href]", &LINK)) {
        let Some(parsed) = parse_fragment_url(&extract_attr(link, "href")) else {
            continue;
        };
        let Some(host) = parsed.host_str() else {
            continue;
        };
        if host.eq_ignore_ascii_case("tonviewer.com")
            || host.eq_ignore_ascii_case("www.tonviewer.com")
        {
            let addr = parsed.path().trim_matches('/');
            if !addr.is_empty() {
                return Some(addr.to_string());
            }
        }
        if host.eq_ignore_ascii_case("gram.org") || host.eq_ignore_ascii_case("www.gram.org") {
            let parts: Vec<&str> = parsed.path().trim_matches('/').split('/').collect();
            if parts.len() == 2 && parts[0] == "address" && !parts[1].is_empty() {
                return Some(parts[1].to_string());
            }
        }
    }
    None
}

fn percent_encode_segment(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for byte in segment.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(hex_upper(byte >> 4));
            out.push(hex_upper(byte & 0x0f));
        }
    }
    out
}

fn hex_upper(nibble: u8) -> char {
    match nibble {
        0..=9 => (b'0' + nibble) as char,
        10..=15 => (b'A' + (nibble - 10)) as char,
        _ => unreachable!(),
    }
}

fn encode_query(pairs: &[(&str, &str)]) -> String {
    let mut ser = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in pairs {
        ser.append_pair(k, v);
    }
    ser.finish()
}

fn build_item_path(item_type: ItemType, slug: &str) -> Result<String> {
    let prefix = item_type.url_prefix();
    let trimmed = slug.trim().trim_start_matches('@');
    let stripped = trimmed
        .strip_prefix(prefix)
        .and_then(|s| s.strip_prefix('/'))
        .unwrap_or(trimmed);
    if stripped.is_empty() || stripped == "." || stripped == ".." {
        return Err(Error::Invalid);
    }
    Ok(format!("/{prefix}/{}", percent_encode_segment(stripped)))
}

fn normalize_number_slug(number: &str) -> String {
    number
        .chars()
        .filter(|&ch| ch != '+' && ch != '-' && !is_space(ch))
        .collect()
}

fn normalize_attr_name(field: &str) -> Result<String> {
    let inner = field
        .strip_prefix("attr[")
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(field)
        .trim();
    if inner.eq_ignore_ascii_case("model") {
        Ok("Model".to_string())
    } else if inner.eq_ignore_ascii_case("backdrop") {
        Ok("Backdrop".to_string())
    } else if inner.eq_ignore_ascii_case("symbol") {
        Ok("Symbol".to_string())
    } else {
        Err(Error::Invalid)
    }
}

// ---------------------------------------------------------------------------
// Response / JSON / embedded state helpers
// ---------------------------------------------------------------------------

fn check_api_error(value: &Value) -> Result<&serde_json::Map<String, Value>> {
    let obj = value.as_object().ok_or(Error::Api)?;
    if obj.get("need_ton").and_then(Value::as_bool) == Some(true) {
        return Err(Error::Unauthorized);
    }
    if let Some(error) = obj.get("error").and_then(Value::as_str) {
        if !error.is_empty() {
            let lowered = error.to_ascii_lowercase();
            if lowered.contains("session expired") || lowered.contains("unauthorized") {
                return Err(Error::Unauthorized);
            }
            if lowered.contains("invoice expired") {
                return Err(Error::Expired);
            }
            return Err(Error::Api);
        }
    }
    Ok(obj)
}

fn parse_first_json_object(source: &str) -> Option<Value> {
    let trimmed = source.trim_start();
    Deserializer::from_str(trimmed)
        .into_iter::<Value>()
        .next()
        .and_then(std::result::Result::ok)
        .filter(Value::is_object)
}

fn extract_call_json(html: &str, marker: &str) -> Option<Value> {
    let mut rest = html;
    while let Some(pos) = rest.find(marker) {
        // Ensure word boundary before marker when marker starts with identifier char.
        if pos > 0 {
            let prev = rest.as_bytes()[pos - 1];
            if prev.is_ascii_alphanumeric() || prev == b'_' {
                rest = &rest[pos + marker.len()..];
                continue;
            }
        }
        let after = &rest[pos + marker.len()..];
        let after = after.trim_start();
        if let Some(args) = after.strip_prefix('(') {
            if let Some(obj) = parse_first_json_object(args) {
                return Some(obj);
            }
        }
        rest = after;
    }
    None
}

/// Normalize either a Fragment AJAX page JSON response (`{"h": ..., "s": ...}`)
/// or a full HTML document (extracting `ajInit({...}).state` if present).
pub fn parse_page_response(body: &str) -> Result<(String, Value)> {
    let trimmed = body.trim_start();
    if trimmed.starts_with('{') {
        let value: Value = serde_json::from_str(trimmed).map_err(|_| Error::Api)?;
        let obj = check_api_error(&value)?;
        let html = obj
            .get("h")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let state = obj
            .get("s")
            .cloned()
            .unwrap_or_else(|| Value::Object(serde_json::Map::new()));
        return Ok((html, state));
    }
    let state = extract_call_json(body, "ajInit")
        .and_then(|v| v.get("state").cloned())
        .unwrap_or_else(|| Value::Object(serde_json::Map::new()));
    Ok((body.to_string(), state))
}

fn state_ton_rate(state: &Value) -> f64 {
    state.get("tonRate").and_then(Value::as_f64).unwrap_or(0.0)
}

fn state_str<'a>(state: &'a Value, key: &str) -> Option<&'a str> {
    state.get(key).and_then(Value::as_str)
}

fn next_page_cursor(cursor: Option<String>, seen: &mut HashSet<String>) -> Result<Option<String>> {
    let Some(cursor) = cursor else {
        return Ok(None);
    };
    if cursor.is_empty() || cursor == "0" {
        return Ok(None);
    }
    if !seen.insert(cursor.clone()) {
        return Err(Error::Duplicate);
    }
    Ok(Some(cursor))
}

fn parse_u64_cursor(value: Option<&Value>) -> Option<u64> {
    let value = value?;
    match value {
        Value::Number(n) => n.as_u64(),
        Value::String(s) if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) => {
            s.parse::<u64>().ok()
        }
        _ => None,
    }
}

fn extract_search_html(obj: &serde_json::Map<String, Value>) -> String {
    if let Some(html) = obj.get("html").and_then(Value::as_str) {
        return html.to_string();
    }
    let body = obj.get("body").and_then(Value::as_str).unwrap_or("");
    let foot = obj.get("foot").and_then(Value::as_str).unwrap_or("");
    format!("{body}{foot}")
}

fn api_next_offset_str(obj: &serde_json::Map<String, Value>) -> Option<String> {
    match obj.get("next_offset_id") {
        Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
        Some(Value::Number(n)) => Some(n.to_string()),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Public HTML parsers (parity with FragmentAPI/utils/html.py)
// ---------------------------------------------------------------------------

fn row_status(row: ElementRef<'_>) -> Option<String> {
    static STATUS_ATTR: OnceLock<Selector> = OnceLock::new();
    static GRID_STATUS: OnceLock<Selector> = OnceLock::new();
    static CELL_STATUS: OnceLock<Selector> = OnceLock::new();
    static TM_VALUE: OnceLock<Selector> = OnceLock::new();
    static TIME: OnceLock<Selector> = OnceLock::new();

    if let Some(node) = first_match(
        row,
        &[
            sel("[class*=\"tm-status-\"]", &STATUS_ATTR),
            sel(".tm-grid-item-status", &GRID_STATUS),
            sel(".table-cell-status", &CELL_STATUS),
        ],
    ) {
        let value = extract_status(node);
        return if value.is_empty() { None } else { Some(value) };
    }

    for node in row.select(sel(".tm-value", &TM_VALUE)).skip(1) {
        let value = extract_status(node);
        if value.is_empty() || value.starts_with('@') || value.starts_with('+') {
            continue;
        }
        if node.select(sel("time", &TIME)).next().is_some() {
            continue;
        }
        if node.value().classes().any(|c| c == "icon-ton") {
            continue;
        }
        if parse_numeric(&value).is_some() {
            continue;
        }
        return Some(value);
    }
    None
}

/// Parse username, number, or gift table rows from full tables or bare fragments.
pub fn parse_auction_rows(html: &str, prefixes: &[&str]) -> Vec<ListingItem> {
    static ROW: OnceLock<Selector> = OnceLock::new();
    static NAME_CELL: OnceLock<Selector> = OnceLock::new();
    static NAME_FALLBACK: OnceLock<Selector> = OnceLock::new();
    static ICON_TON: OnceLock<Selector> = OnceLock::new();

    let tree = parse_html_fragment(html);
    let mut items = Vec::new();
    for row in tree.select(sel("tr.tm-row-selectable", &ROW)) {
        let Some((_, slug)) = extract_asset_link(row, prefixes) else {
            continue;
        };
        let name = first_match(
            row,
            &[
                sel(".table-cell-value.tm-value", &NAME_CELL),
                sel(".tm-value", &NAME_FALLBACK),
            ],
        )
        .map(extract_text)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| slug.clone());
        items.push(ListingItem {
            slug,
            name,
            status: row_status(row),
            price: format_price(row.select(sel(".icon-ton", &ICON_TON)).next()),
            date: extract_date(row),
        });
    }
    items
}

/// Read a listing pagination cursor from a page or pagination-only fragment.
pub fn parse_listing_offset(html: &str, pager: &str) -> Option<String> {
    let selector_str = format!("{pager}[data-next-offset]");
    let selector = Selector::parse(&selector_str).ok()?;
    let tree = parse_html_fragment(html);
    extract_offset(tree.root_element(), &selector)
}

fn ends_with_item_number(name: &str, number: &str) -> bool {
    let Some(stripped) = name.strip_suffix(number) else {
        return false;
    };
    let trimmed = stripped.trim_end_matches(is_space);
    trimmed.ends_with('#')
}

/// Parse gift cards or table rows while retaining the numeric listing cursor.
pub fn parse_gift_items(html: &str) -> (Vec<ListingItem>, Option<u64>) {
    static CARD: OnceLock<Selector> = OnceLock::new();
    static ITEM_NAME: OnceLock<Selector> = OnceLock::new();
    static ITEM_NUM: OnceLock<Selector> = OnceLock::new();
    static GRID_STATUS: OnceLock<Selector> = OnceLock::new();
    static GRID_TON: OnceLock<Selector> = OnceLock::new();
    static ICON_TON: OnceLock<Selector> = OnceLock::new();
    static OFFSET: OnceLock<Selector> = OnceLock::new();

    let tree = parse_html_fragment(html);
    let mut items = Vec::new();
    for card in tree.select(sel("a.tm-grid-item", &CARD)) {
        let Some(slug) = extract_asset_slug(&extract_attr(card, "href"), &["gift"]) else {
            continue;
        };
        let mut name = card
            .select(sel(".item-name", &ITEM_NAME))
            .next()
            .map(extract_text)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| slug.clone());
        let number = card
            .select(sel(".item-num", &ITEM_NUM))
            .next()
            .map(extract_text)
            .unwrap_or_default();
        let number = number.trim_start_matches('#').trim();
        if !number.is_empty() && !ends_with_item_number(&name, number) {
            name = format!("{name} #{number}");
        }
        let status = card
            .select(sel(".tm-grid-item-status", &GRID_STATUS))
            .next()
            .map(extract_status)
            .filter(|s| !s.is_empty());
        let price = format_price(first_match(
            card,
            &[
                sel(".tm-grid-item-value.icon-ton", &GRID_TON),
                sel(".icon-ton", &ICON_TON),
            ],
        ));
        items.push(ListingItem {
            slug,
            name,
            status,
            price,
            date: extract_date(card),
        });
    }
    let cursor =
        extract_offset(tree.root_element(), sel("[data-next-offset]", &OFFSET)).and_then(|c| {
            if !c.is_empty() && c.bytes().all(|b| b.is_ascii_digit()) {
                c.parse::<u64>().ok()
            } else {
                None
            }
        });
    if items.is_empty() {
        (parse_auction_rows(html, &["gift"]), cursor)
    } else {
        (items, cursor)
    }
}

fn heading_matches(el: ElementRef<'_>, title: &str) -> bool {
    let text = extract_words(el).to_lowercase();
    let expected = title.to_lowercase();
    if text == expected {
        return true;
    }
    let Some(rest) = text.strip_prefix(&expected) else {
        return false;
    };
    let rest = rest.trim();
    if rest.is_empty() {
        return true;
    }
    let inner = rest
        .strip_prefix('(')
        .and_then(|s| s.strip_suffix(')'))
        .or_else(|| rest.strip_prefix('[').and_then(|s| s.strip_suffix(']')))
        .unwrap_or(rest)
        .trim();
    is_digits_and_separators(inner)
}

fn history_scope<'a>(tree: &'a Html, title: &str, marker: &Selector) -> Option<ElementRef<'a>> {
    static SECTION: OnceLock<Selector> = OnceLock::new();
    static H3: OnceLock<Selector> = OnceLock::new();
    static H2: OnceLock<Selector> = OnceLock::new();
    static HEADER_TEXT: OnceLock<Selector> = OnceLock::new();
    static HEADINGS: OnceLock<Selector> = OnceLock::new();
    static TR: OnceLock<Selector> = OnceLock::new();

    for section in tree.select(sel("section", &SECTION)) {
        if let Some(heading) = first_match(
            section,
            &[
                sel("h3", &H3),
                sel("h2", &H2),
                sel(".tm-section-header-text", &HEADER_TEXT),
            ],
        ) {
            if heading_matches(heading, title) {
                return Some(section);
            }
        }
    }

    for heading in tree.select(sel("h3, h2", &HEADINGS)) {
        if !heading_matches(heading, title) {
            continue;
        }
        let mut parent = heading.parent();
        while let Some(node) = parent {
            let Some(el) = ElementRef::wrap(node) else {
                break;
            };
            let tag = el.value().name();
            if tag.eq_ignore_ascii_case("body") || tag.eq_ignore_ascii_case("html") {
                break;
            }
            if el.select(sel("tr", &TR)).next().is_some() {
                return Some(el);
            }
            parent = el.parent();
        }
    }

    if tree.select(marker).next().is_some()
        && tree.select(sel("h2, h3", &HEADINGS)).next().is_none()
    {
        return Some(tree.root_element());
    }
    None
}

struct RawHistoryRow {
    price: Option<String>,
    price_label: Option<String>,
    date: Option<String>,
    wallet: Option<String>,
}

fn parse_history_rows(
    html: &str,
    section_title: &str,
    marker_selector: &str,
) -> (Vec<RawHistoryRow>, Option<String>) {
    static TR: OnceLock<Selector> = OnceLock::new();
    static TD: OnceLock<Selector> = OnceLock::new();
    static ICON_TON: OnceLock<Selector> = OnceLock::new();
    static VALUE_PRIMARY: OnceLock<Selector> = OnceLock::new();
    static VALUE_FALLBACK: OnceLock<Selector> = OnceLock::new();
    static ANY_OFFSET: OnceLock<Selector> = OnceLock::new();

    let tree = parse_html_fragment(html);
    let Ok(marker) = Selector::parse(marker_selector) else {
        return (Vec::new(), None);
    };
    let Some(scope) = history_scope(&tree, section_title, &marker) else {
        return (Vec::new(), None);
    };

    let mut entries = Vec::new();
    for row in scope.select(sel("tr", &TR)) {
        if row.select(sel("td", &TD)).next().is_none() {
            continue;
        }
        let mut price = row
            .select(sel(".icon-ton", &ICON_TON))
            .next()
            .map(extract_text)
            .map(|t| clean_price(&t))
            .filter(|s| !s.is_empty());
        let mut price_label = None;
        if price.is_none() {
            let value = first_match(
                row,
                &[
                    sel(".table-cell-value.tm-value", &VALUE_PRIMARY),
                    sel(".table-cell-value", &VALUE_FALLBACK),
                ],
            )
            .map(extract_text)
            .unwrap_or_default();
            if value.eq_ignore_ascii_case("transferred") {
                price_label = Some("Transferred".to_string());
            } else if let Some(numeric) = parse_numeric(&value) {
                price = Some(numeric);
            }
        }
        let date = extract_date(row);
        let wallet = extract_wallet_address(row);
        if price.is_none() && price_label.is_none() && date.is_none() && wallet.is_none() {
            continue;
        }
        entries.push(RawHistoryRow {
            price,
            price_label,
            date,
            wallet,
        });
    }

    let marker_offset_sel = format!("{marker_selector}[data-next-offset]");
    let cursor = Selector::parse(&marker_offset_sel)
        .ok()
        .and_then(|s| extract_offset(scope, &s))
        .or_else(|| extract_offset(scope, sel("[data-next-offset]", &ANY_OFFSET)));
    (entries, cursor)
}

/// Read item bid history.
pub fn parse_bid_history(html: &str) -> (Vec<BidHistoryEntry>, Option<String>) {
    let (rows, cursor) = parse_history_rows(html, "Bid History", ".js-load-more-orders");
    let entries = rows
        .into_iter()
        .map(|row| BidHistoryEntry {
            price: row.price,
            date: row.date,
            wallet: row.wallet,
        })
        .collect();
    (entries, cursor)
}

/// Read item ownership history, retaining `"Transferred"` labels.
pub fn parse_owner_history(html: &str) -> (Vec<OwnerHistoryEntry>, Option<String>) {
    let (rows, cursor) = parse_history_rows(html, "Ownership History", ".js-load-more-owners");
    let entries = rows
        .into_iter()
        .map(|row| OwnerHistoryEntry {
            price: row.price_label.or(row.price),
            date: row.date,
            wallet: row.wallet,
        })
        .collect();
    (entries, cursor)
}

/// Read item offer history.
pub fn parse_offer_history(html: &str) -> (Vec<OfferHistoryEntry>, Option<String>) {
    let (rows, cursor) = parse_history_rows(html, "Latest Offers", ".js-load-more-offers");
    let entries = rows
        .into_iter()
        .map(|row| OfferHistoryEntry {
            price: row.price,
            date: row.date,
            wallet: row.wallet,
        })
        .collect();
    (entries, cursor)
}

/// Read the item-level status badge.
pub fn parse_item_status(html: &str) -> String {
    static STATUS: OnceLock<Selector> = OnceLock::new();
    let tree = parse_html_fragment(html);
    tree.select(sel("[class*=\"tm-section-header-status\"]", &STATUS))
        .next()
        .map(extract_status)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Unknown".to_string())
}

/// Read the owner wallet from the item summary section.
pub fn parse_sold_owner(html: &str) -> Option<String> {
    static SUMMARY: OnceLock<Selector> = OnceLock::new();
    let tree = parse_html_fragment(html);
    tree.select(sel(".tm-section-bid-info", &SUMMARY))
        .next()
        .and_then(extract_wallet_address)
}

fn auction_label(value: &str) -> Option<&'static str> {
    let normalized = normalize_words(value);
    let key = normalized.trim_end_matches(':').to_lowercase();
    match key.as_str() {
        "highest bid" | "current bid" => Some("highest_bid"),
        "bid step" => Some("bid_step"),
        "minimum bid" | "min bid" => Some("minimum_bid"),
        "sell price" | "sale price" => Some("sell_price"),
        "buy now" | "buy now price" => Some("buy_now_price"),
        _ => None,
    }
}

fn set_auction_field(info: &mut AuctionInfo, key: &str, value: String, overwrite: bool) {
    let slot = match key {
        "highest_bid" => &mut info.highest_bid,
        "bid_step" => &mut info.bid_step,
        "minimum_bid" => &mut info.minimum_bid,
        "sell_price" => &mut info.sell_price,
        "buy_now_price" => &mut info.buy_now_price,
        _ => return,
    };
    if overwrite || slot.is_none() {
        *slot = Some(value);
    }
}

/// Associate prices with headings in vertical and horizontal pricing tables.
pub fn parse_auction_info(html: &str) -> AuctionInfo {
    static TABLE: OnceLock<Selector> = OnceLock::new();
    static TR: OnceLock<Selector> = OnceLock::new();
    static TH: OnceLock<Selector> = OnceLock::new();
    static TD: OnceLock<Selector> = OnceLock::new();
    static ICON_TON: OnceLock<Selector> = OnceLock::new();
    static SUMMARY: OnceLock<Selector> = OnceLock::new();
    static CELL: OnceLock<Selector> = OnceLock::new();
    static DESC: OnceLock<Selector> = OnceLock::new();
    static LABEL: OnceLock<Selector> = OnceLock::new();
    static BUY_EXACT: OnceLock<Selector> = OnceLock::new();
    static BUY_CONTAINS: OnceLock<Selector> = OnceLock::new();

    let tree = parse_html_fragment(html);
    let mut info = AuctionInfo::default();

    for table in tree.select(sel("table", &TABLE)) {
        let rows: Vec<ElementRef<'_>> = table.select(sel("tr", &TR)).collect();
        for (index, row) in rows.iter().enumerate() {
            let headers: Vec<ElementRef<'_>> = row.select(sel("th", &TH)).collect();
            let cells: Vec<ElementRef<'_>> = row.select(sel("td", &TD)).collect();

            if headers.len() == 1 && !cells.is_empty() {
                if let Some(key) = auction_label(&extract_words(headers[0])) {
                    if let Some(ton) = row.select(sel(".icon-ton", &ICON_TON)).next() {
                        if let Some(price) = parse_numeric(&extract_text(ton)) {
                            set_auction_field(&mut info, key, price, false);
                        }
                    }
                }
            }

            if headers.len() > 1 {
                for later in &rows[index + 1..] {
                    let later_cells: Vec<ElementRef<'_>> = later.select(sel("td", &TD)).collect();
                    if later_cells.len() != headers.len() {
                        continue;
                    }
                    for (header, cell) in headers.iter().zip(later_cells.iter()) {
                        if let Some(key) = auction_label(&extract_words(*header)) {
                            if let Some(ton) = cell.select(sel(".icon-ton", &ICON_TON)).next() {
                                if let Some(price) = parse_numeric(&extract_text(ton)) {
                                    set_auction_field(&mut info, key, price, false);
                                }
                            }
                        }
                    }
                    break;
                }
            }

            if cells.len() >= 2 {
                if let Some(key) = auction_label(&extract_words(cells[0])) {
                    if let Some(ton) = cells[1].select(sel(".icon-ton", &ICON_TON)).next() {
                        if let Some(price) = parse_numeric(&extract_text(ton)) {
                            set_auction_field(&mut info, key, price, false);
                        }
                    }
                }
            }
        }
    }

    if let Some(summary) = tree.select(sel(".tm-section-bid-info", &SUMMARY)).next() {
        for cell in summary.select(sel(".table-cell", &CELL)) {
            if let Some(label) = first_match(
                cell,
                &[
                    sel(".table-cell-desc", &DESC),
                    sel(".table-cell-label", &LABEL),
                ],
            ) {
                if let Some(key) = auction_label(&extract_words(label)) {
                    if let Some(ton) = cell.select(sel(".icon-ton", &ICON_TON)).next() {
                        if let Some(price) = parse_numeric(&extract_text(ton)) {
                            set_auction_field(&mut info, key, price, false);
                        }
                    }
                }
            }
        }
    }

    if let Some(buy) = first_match(
        tree.root_element(),
        &[
            sel(".js-buy-now-btn[data-bid-amount]", &BUY_EXACT),
            sel(
                "[class*=\"js-buy-now-btn\"][data-bid-amount]",
                &BUY_CONTAINS,
            ),
        ],
    ) {
        let amount = extract_attr(buy, "data-bid-amount");
        info.buy_now_price = if amount.is_empty() {
            None
        } else {
            Some(amount)
        };
    }

    info
}

/// Read gift property values separately from their rarity badges.
pub fn parse_gift_attributes(html: &str) -> Vec<GiftAttribute> {
    static TR: OnceLock<Selector> = OnceLock::new();
    static TD: OnceLock<Selector> = OnceLock::new();
    static LABEL: OnceLock<Selector> = OnceLock::new();
    static VAL_PRIMARY: OnceLock<Selector> = OnceLock::new();
    static VAL_FALLBACK: OnceLock<Selector> = OnceLock::new();
    static ICON_TON: OnceLock<Selector> = OnceLock::new();
    static LINK: OnceLock<Selector> = OnceLock::new();
    static RARITY: OnceLock<Selector> = OnceLock::new();

    let tree = parse_html_fragment(html);
    let mut result = Vec::new();
    for row in tree.select(sel("tr", &TR)) {
        let cells: Vec<ElementRef<'_>> = row.select(sel("td", &TD)).collect();
        if cells.len() < 2 {
            continue;
        }
        let label = cells[0]
            .select(sel(".table-cell", &LABEL))
            .next()
            .unwrap_or(cells[0]);
        let name = extract_words(label);
        if name.is_empty()
            || name.eq_ignore_ascii_case("owner")
            || name.eq_ignore_ascii_case("issued")
        {
            continue;
        }
        let Some(value_node) = first_match(
            cells[1],
            &[
                sel(".table-cell-value.tm-value", &VAL_PRIMARY),
                sel(".table-cell-value", &VAL_FALLBACK),
            ],
        ) else {
            continue;
        };
        if value_node
            .select(sel(".icon-ton", &ICON_TON))
            .next()
            .is_some()
        {
            continue;
        }
        let rarity_sel = sel(".tm-rarity", &RARITY);
        let value = if let Some(link) = value_node.select(sel("a", &LINK)).next() {
            extract_words(link)
        } else {
            extract_without(value_node, rarity_sel, true)
        };
        if value.is_empty() {
            continue;
        }
        let rarity = cells[1]
            .select(rarity_sel)
            .next()
            .map(extract_words)
            .filter(|s| !s.is_empty());
        result.push(GiftAttribute {
            name,
            value,
            rarity,
        });
    }
    result
}

/// Read gift issuance information from the matching property row.
pub fn parse_gift_issued(html: &str) -> Option<String> {
    static TR: OnceLock<Selector> = OnceLock::new();
    static TD: OnceLock<Selector> = OnceLock::new();
    static VAL_PRIMARY: OnceLock<Selector> = OnceLock::new();
    static VAL_FALLBACK: OnceLock<Selector> = OnceLock::new();

    let tree = parse_html_fragment(html);
    for row in tree.select(sel("tr", &TR)) {
        let cells: Vec<ElementRef<'_>> = row.select(sel("td", &TD)).collect();
        if cells.len() < 2 {
            continue;
        }
        if !extract_words(cells[0]).eq_ignore_ascii_case("issued") {
            continue;
        }
        let node = first_match(
            cells[1],
            &[
                sel(".table-cell-value", &VAL_PRIMARY),
                sel(".tm-value", &VAL_FALLBACK),
            ],
        )
        .unwrap_or(cells[1]);
        let value = extract_words(node);
        return if value.is_empty() { None } else { Some(value) };
    }
    None
}

fn find_dollar_price(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'$' {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if j < bytes.len() && bytes[j].is_ascii_digit() {
                let start = j;
                while j < bytes.len() {
                    let ch = text[j..].chars().next()?;
                    if ch.is_ascii_digit() || ch == ',' || is_space(ch) {
                        j += ch.len_utf8();
                    } else {
                        break;
                    }
                }
                if j < bytes.len() && bytes[j] == b'.' {
                    let dot = j;
                    j += 1;
                    let frac_start = j;
                    while j < bytes.len() && bytes[j].is_ascii_digit() {
                        j += 1;
                    }
                    if j == frac_start {
                        j = dot;
                    }
                }
                if let Some(num) = parse_numeric(&text[start..j]) {
                    return Some(num);
                }
            }
        }
        i += 1;
    }
    None
}

/// Read native TON and USD prices without rounding nested fractional spans.
pub fn parse_stars_price_from_html(html: &str) -> (Option<String>, Option<String>) {
    static ICON_TON: OnceLock<Selector> = OnceLock::new();
    static ICON_USD: OnceLock<Selector> = OnceLock::new();

    let tree = parse_html_fragment(html);
    let native = tree
        .select(sel(".icon-ton", &ICON_TON))
        .next()
        .and_then(|el| parse_numeric(&extract_text(el)));
    let usd = tree
        .select(sel(".icon-usd", &ICON_USD))
        .next()
        .and_then(|el| parse_numeric(&extract_text(el)))
        .or_else(|| {
            let full_text = extract_text(tree.root_element());
            find_dollar_price(&full_text)
        });
    (native, usd)
}

/// Read available Stars packages and merge duplicate responsive controls.
pub fn parse_stars_packages(html: &str) -> Vec<StarsPrice> {
    static LABEL: OnceLock<Selector> = OnceLock::new();
    static INPUT: OnceLock<Selector> = OnceLock::new();

    let tree = parse_html_fragment(html);
    let mut order: Vec<u64> = Vec::new();
    let mut map: HashMap<u64, StarsPrice> = HashMap::new();

    for label in tree.select(sel("label", &LABEL)) {
        let Some(input) = label.select(sel("input[name=\"stars\"]", &INPUT)).next() else {
            continue;
        };
        let qty_str = extract_attr(input, "value");
        if qty_str.is_empty() || !qty_str.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(count) = qty_str.parse::<u64>() else {
            continue;
        };
        if count == 0 {
            continue;
        }
        let (Some(native), usd) = parse_stars_price_from_html(&label.html()) else {
            continue;
        };
        let usd_price = usd.unwrap_or_else(|| {
            map.get(&count)
                .map(|p| p.usd_price.clone())
                .unwrap_or_else(|| "0".to_string())
        });
        if !map.contains_key(&count) {
            order.push(count);
        }
        map.insert(
            count,
            StarsPrice {
                stars: count,
                gram_price: native,
                usd_price,
            },
        );
    }

    order.into_iter().filter_map(|k| map.remove(&k)).collect()
}

/// Read Premium duration options without including discount badges in labels.
pub fn parse_premium_options(html: &str) -> Vec<PremiumPriceOption> {
    static LABEL: OnceLock<Selector> = OnceLock::new();
    static INPUT: OnceLock<Selector> = OnceLock::new();
    static RADIO_LABEL: OnceLock<Selector> = OnceLock::new();
    static BADGE: OnceLock<Selector> = OnceLock::new();

    let tree = parse_html_fragment(html);
    let mut order: Vec<u64> = Vec::new();
    let mut map: HashMap<u64, PremiumPriceOption> = HashMap::new();

    for label in tree.select(sel("label", &LABEL)) {
        let Some(input) = label.select(sel("input[name=\"months\"]", &INPUT)).next() else {
            continue;
        };
        let months_str = extract_attr(input, "value");
        if months_str.is_empty() || !months_str.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(months) = months_str.parse::<u64>() else {
            continue;
        };
        if months == 0 {
            continue;
        }
        let (Some(native), usd) = parse_stars_price_from_html(&label.html()) else {
            continue;
        };
        let badge_sel = sel(".tm-radio-label-badge", &BADGE);
        let text = label
            .select(sel(".tm-radio-label", &RADIO_LABEL))
            .next()
            .map(|el| extract_without(el, badge_sel, true))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("{months} months"));
        let discount = label
            .select(badge_sel)
            .next()
            .map(extract_words)
            .filter(|s| !s.is_empty())
            .or_else(|| map.get(&months).and_then(|p| p.discount.clone()));
        let usd_price = usd.unwrap_or_else(|| {
            map.get(&months)
                .map(|p| p.usd_price.clone())
                .unwrap_or_else(|| "0".to_string())
        });
        if !map.contains_key(&months) {
            order.push(months);
        }
        map.insert(
            months,
            PremiumPriceOption {
                months,
                label: text,
                gram_price: native,
                usd_price,
                discount,
            },
        );
    }

    order.into_iter().filter_map(|k| map.remove(&k)).collect()
}

fn data_rows<'a>(tree: &'a Html) -> Vec<ElementRef<'a>> {
    static TR: OnceLock<Selector> = OnceLock::new();
    static TD: OnceLock<Selector> = OnceLock::new();
    static TH: OnceLock<Selector> = OnceLock::new();
    tree.select(sel("tr", &TR))
        .filter(|row| {
            row.select(sel("td", &TD)).next().is_some()
                && row.select(sel("th", &TH)).next().is_none()
        })
        .collect()
}

/// Read account Stars history entries.
pub fn parse_stars_history(html: &str) -> Vec<StarsTransaction> {
    static RECIPIENT: OnceLock<Selector> = OnceLock::new();
    static STARS: OnceLock<Selector> = OnceLock::new();
    static ICON_TON: OnceLock<Selector> = OnceLock::new();

    let tree = parse_html_fragment(html);
    let mut result = Vec::new();
    for row in data_rows(&tree) {
        let recipient = row
            .select(sel(".tm-inline-nowrap", &RECIPIENT))
            .next()
            .map(extract_text)
            .unwrap_or_default();
        let recipient = recipient.trim_start_matches('@').to_string();
        if recipient.is_empty() {
            continue;
        }
        let stars = row
            .select(sel(".tm-value.tm-nowrap", &STARS))
            .next()
            .map(extract_text)
            .map(|t| parse_integer_amount(&t))
            .unwrap_or(0);
        let price_gram = row
            .select(sel(".icon-ton", &ICON_TON))
            .next()
            .map(extract_text)
            .map(|t| clean_price(&t))
            .unwrap_or_default();
        result.push(StarsTransaction {
            recipient,
            stars,
            price_gram,
            date: extract_date(row).unwrap_or_default(),
        });
    }
    result
}

fn contains_duration_word(value: &str) -> bool {
    value
        .split(|ch: char| !ch.is_ascii_alphabetic())
        .any(|word| {
            word.eq_ignore_ascii_case("month")
                || word.eq_ignore_ascii_case("months")
                || word.eq_ignore_ascii_case("year")
                || word.eq_ignore_ascii_case("years")
        })
}

/// Read account Premium history entries without confusing recipient and duration.
pub fn parse_premium_history(html: &str) -> Vec<PremiumTransaction> {
    static RECIPIENT: OnceLock<Selector> = OnceLock::new();
    static NOWRAP: OnceLock<Selector> = OnceLock::new();
    static SKIP_INNER: OnceLock<Selector> = OnceLock::new();
    static ICON_TON: OnceLock<Selector> = OnceLock::new();

    let tree = parse_html_fragment(html);
    let mut result = Vec::new();
    for row in data_rows(&tree) {
        let recipient = row
            .select(sel(".tm-inline-nowrap", &RECIPIENT))
            .next()
            .map(extract_text)
            .unwrap_or_default();
        let recipient = recipient.trim_start_matches('@').to_string();
        if recipient.is_empty() {
            continue;
        }
        let mut duration = String::new();
        for node in row.select(sel(".tm-nowrap", &NOWRAP)) {
            let value = extract_words(node);
            if contains_duration_word(&value) {
                duration = value;
                break;
            }
        }
        if duration.is_empty() {
            for node in row.select(sel(".tm-nowrap", &NOWRAP)) {
                if node
                    .select(sel(".tm-inline-nowrap, .icon-ton, time", &SKIP_INNER))
                    .next()
                    .is_some()
                {
                    continue;
                }
                if node.value().classes().any(|c| c == "tm-inline-nowrap") {
                    continue;
                }
                let value = extract_words(node);
                if !value.is_empty() {
                    duration = value;
                    break;
                }
            }
        }
        let price_gram = row
            .select(sel(".icon-ton", &ICON_TON))
            .next()
            .map(extract_text)
            .map(|t| clean_price(&t))
            .unwrap_or_default();
        result.push(PremiumTransaction {
            recipient,
            duration,
            price_gram,
            date: extract_date(row).unwrap_or_default(),
        });
    }
    result
}

/// Read Ads top-up history without concatenating fractional digits into integers.
pub fn parse_topup_history(html: &str) -> Vec<TopupTransaction> {
    static TME_LINK: OnceLock<Selector> = OnceLock::new();
    static ICON_TON: OnceLock<Selector> = OnceLock::new();

    let tree = parse_html_fragment(html);
    let mut result = Vec::new();
    for row in data_rows(&tree) {
        let Some(link) = row.select(sel("a[href*=\"t.me/\"]", &TME_LINK)).next() else {
            continue;
        };
        let mut recipient = extract_text(link).trim_start_matches('@').to_string();
        if recipient.is_empty() {
            if let Ok(parsed) = Url::parse(&extract_attr(link, "href")) {
                recipient = parsed.path().trim_matches('/').to_string();
            }
        }
        if recipient.is_empty() {
            continue;
        }
        let amount = row
            .select(sel(".icon-ton", &ICON_TON))
            .next()
            .map(extract_text)
            .map(|t| parse_integer_amount(&t))
            .unwrap_or(0);
        result.push(TopupTransaction {
            recipient,
            amount,
            date: extract_date(row).unwrap_or_default(),
        });
    }
    result
}

/// Read Telegram and wallet details from a full-page header.
pub fn parse_profile(html: &str) -> ProfileInfo {
    static MENU_ACCOUNT: OnceLock<Selector> = OnceLock::new();
    static MENU_NAME: OnceLock<Selector> = OnceLock::new();
    static MENU_PHOTO: OnceLock<Selector> = OnceLock::new();
    static MENU_WALLET: OnceLock<Selector> = OnceLock::new();
    static HEAD_ITEM: OnceLock<Selector> = OnceLock::new();
    static ACCOUNT_PHOTO: OnceLock<Selector> = OnceLock::new();
    static WALLET: OnceLock<Selector> = OnceLock::new();
    static ITEM_HEAD: OnceLock<Selector> = OnceLock::new();
    static ITEM_DESC: OnceLock<Selector> = OnceLock::new();
    static VERIFIED: OnceLock<Selector> = OnceLock::new();

    let tree = parse_html_fragment(html);
    let wallet_address = extract_call_json(html, "Wallet.init")
        .and_then(|v| v.get("address").and_then(Value::as_str).map(str::to_string))
        .filter(|addr| {
            !addr.is_empty()
                && !addr.eq_ignore_ascii_case("false")
                && !addr.eq_ignore_ascii_case("null")
        });

    let menu_account = tree
        .select(sel(".tm-menu-tg-account", &MENU_ACCOUNT))
        .next();
    let mut account = None;
    let mut wallet = None;
    for row in tree.select(sel(".tm-settings-head-item", &HEAD_ITEM)) {
        if row
            .select(sel(".tm-settings-account-photo", &ACCOUNT_PHOTO))
            .next()
            .is_some()
        {
            account = Some(row);
        }
        if row.select(sel(".tm-wallet", &WALLET)).next().is_some() {
            wallet = Some(row);
        }
    }

    let name = account
        .and_then(|a| a.select(sel(".tm-settings-item-head", &ITEM_HEAD)).next())
        .map(extract_words)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            menu_account
                .and_then(|m| m.select(sel(".tm-menu-tg-account-name", &MENU_NAME)).next())
                .map(extract_words)
        })
        .unwrap_or_default();

    let username = account
        .and_then(|a| a.select(sel(".tm-settings-item-desc", &ITEM_DESC)).next())
        .map(extract_text)
        .map(|s| s.trim_start_matches('@').to_string())
        .unwrap_or_default();

    let photo_url = account
        .and_then(|a| {
            a.select(sel(".tm-settings-account-photo", &ACCOUNT_PHOTO))
                .next()
        })
        .and_then(extract_image)
        .or_else(|| {
            menu_account
                .and_then(|m| {
                    m.select(sel(".tm-menu-tg-account-photo", &MENU_PHOTO))
                        .next()
                })
                .and_then(extract_image)
        });

    let wallet_label = wallet
        .and_then(|w| w.select(sel(".tm-wallet", &WALLET)).next())
        .map(extract_text)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            tree.select(sel(".tm-menu-account-address .tm-wallet", &MENU_WALLET))
                .next()
                .map(extract_text)
                .filter(|s| !s.is_empty())
        });

    let is_verified = |row: Option<ElementRef<'_>>| {
        row.and_then(|r| r.select(sel(".tm-badge-verified", &VERIFIED)).next())
            .is_some()
    };

    ProfileInfo {
        name,
        username,
        photo_url,
        wallet_address,
        wallet_label,
        identity_verified: is_verified(account),
        wallet_verified: is_verified(wallet),
    }
}

fn tab_total(tree: &Html, item_type: &str, bids: bool) -> Option<usize> {
    static LINK: OnceLock<Selector> = OnceLock::new();
    static SPAN: OnceLock<Selector> = OnceLock::new();
    static ACTIVE_COUNT: OnceLock<Selector> = OnceLock::new();
    static ACTIVE_BADGE: OnceLock<Selector> = OnceLock::new();
    static ACTIVE_SPAN: OnceLock<Selector> = OnceLock::new();

    for link in tree.select(sel("a[href]", &LINK)) {
        let Some(parsed) = parse_fragment_url(&extract_attr(link, "href")) else {
            continue;
        };
        let path = parsed.path().trim_end_matches('/');
        if bids {
            if path != "/my/bids" {
                continue;
            }
            let category = parsed
                .query_pairs()
                .find(|(k, _)| k == "type")
                .map(|(_, v)| v.into_owned())
                .unwrap_or_else(|| "usernames".to_string());
            if category != item_type {
                continue;
            }
        } else if path != format!("/my/{item_type}") {
            continue;
        }
        let spans: Vec<ElementRef<'_>> = link.select(sel("span", &SPAN)).collect();
        for span in spans.into_iter().rev() {
            let value = extract_words(span);
            if is_digits_and_separators(&value) {
                return usize::try_from(parse_count(&value)).ok();
            }
        }
    }

    if let Some(active) = first_match(
        tree.root_element(),
        &[
            sel(".tm-tabs .active .tm-tab-count", &ACTIVE_COUNT),
            sel(".tm-tabs .active .badge", &ACTIVE_BADGE),
            sel(".tm-tabs .active span", &ACTIVE_SPAN),
        ],
    ) {
        let value = extract_words(active);
        if is_digits_and_separators(&value) {
            return usize::try_from(parse_count(&value)).ok();
        }
    }
    None
}

fn account_name(row: ElementRef<'_>, slug: &str, category: AssetCategory) -> String {
    static VAL_PRIMARY: OnceLock<Selector> = OnceLock::new();
    static VAL_FALLBACK: OnceLock<Selector> = OnceLock::new();

    let value = first_match(
        row,
        &[
            sel(".table-cell-value.tm-value", &VAL_PRIMARY),
            sel(".tm-value", &VAL_FALLBACK),
        ],
    )
    .map(extract_text)
    .filter(|s| !s.is_empty())
    .unwrap_or_else(|| slug.to_string());

    if category == AssetCategory::Usernames && value != slug {
        format!("@{}", value.trim_start_matches('@'))
    } else {
        value
    }
}

/// Read authenticated bids for a single asset category.
pub fn parse_my_bids(html: &str, category: AssetCategory) -> (Vec<MyBid>, usize) {
    static ROW: OnceLock<Selector> = OnceLock::new();
    static ICON_TON: OnceLock<Selector> = OnceLock::new();
    static DESC: OnceLock<Selector> = OnceLock::new();

    let tree = parse_html_fragment(html);
    let prefix = category.asset_prefix();
    let item_type = category.as_str();
    let mut items = Vec::new();

    for row in tree.select(sel("tr.tm-row-selectable", &ROW)) {
        let Some((_, slug)) = extract_asset_link(row, &[prefix]) else {
            continue;
        };
        let bid = row
            .select(sel(".icon-ton", &ICON_TON))
            .next()
            .and_then(|el| parse_numeric(&extract_text(el)))
            .and_then(|s| s.parse::<f64>().ok())
            .unwrap_or(0.0);
        let name = account_name(row, &slug, category);
        let image_url = if category == AssetCategory::Gifts {
            extract_image(row)
        } else {
            None
        };
        items.push(MyBid {
            item_type: item_type.to_string(),
            slug,
            name,
            bid,
            status: row_status(row).unwrap_or_else(|| "Unknown".to_string()),
            date: extract_date(row).unwrap_or_default(),
            image_url,
            description: row
                .select(sel(".table-cell-desc", &DESC))
                .next()
                .map(extract_words)
                .filter(|s| !s.is_empty()),
        });
    }

    let total = tab_total(&tree, item_type, true).unwrap_or(items.len());
    (items, total)
}

/// Read Telegram assignment destinations and whether disabling display is offered.
pub fn parse_assign_accounts(html: &str) -> (Vec<TelegramAccount>, bool) {
    static POPUP: OnceLock<Selector> = OnceLock::new();
    static ITEM: OnceLock<Selector> = OnceLock::new();
    static INPUT: OnceLock<Selector> = OnceLock::new();
    static NAME: OnceLock<Selector> = OnceLock::new();
    static DESC: OnceLock<Selector> = OnceLock::new();

    let tree = parse_html_fragment(html);
    let Some(popup) = tree.select(sel(".js-assign-popup", &POPUP)).next() else {
        return (Vec::new(), false);
    };

    let mut order: Vec<String> = Vec::new();
    let mut accounts: HashMap<String, TelegramAccount> = HashMap::new();
    for label in popup.select(sel("label.tm-assign-account-item", &ITEM)) {
        let Some(input) = label.select(sel("input[value]", &INPUT)).next() else {
            continue;
        };
        let id = extract_attr(input, "value");
        let name = label
            .select(sel(".tm-assign-account-name", &NAME))
            .next()
            .map(extract_words)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Unknown".to_string());
        let account_type = label
            .select(sel(".tm-assign-account-desc", &DESC))
            .next()
            .map(extract_words)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Unknown".to_string());
        if !accounts.contains_key(&id) {
            order.push(id.clone());
        }
        accounts.insert(
            id.clone(),
            TelegramAccount {
                id,
                name,
                account_type,
                photo_url: extract_image(label),
            },
        );
    }

    let popup_text = extract_words(popup).replace('\u{2019}', "'").to_lowercase();
    let can_disable = popup_text.contains("don't display on telegram");
    let list = order
        .into_iter()
        .filter_map(|id| accounts.remove(&id))
        .collect();
    (list, can_disable)
}

/// Read owned assets, assignment names, and the requested tab's total count.
pub fn parse_my_assets(
    html: &str,
    category: AssetCategory,
    rows_html: Option<&str>,
) -> (Vec<MyAsset>, usize) {
    static ROW: OnceLock<Selector> = OnceLock::new();
    static ASSIGNED_ATTR: OnceLock<Selector> = OnceLock::new();
    static ASSIGNED_NODE: OnceLock<Selector> = OnceLock::new();
    static DESC: OnceLock<Selector> = OnceLock::new();

    let tree = parse_html_fragment(html);
    let prefix = category.asset_prefix();
    let item_type = category.as_str();
    let (accounts, _) = parse_assign_accounts(html);
    let names: HashMap<String, String> = accounts.into_iter().map(|a| (a.id, a.name)).collect();

    let rows_tree = rows_html.filter(|s| !s.is_empty()).map(parse_html_fragment);
    let rows_root = rows_tree.as_ref().unwrap_or(&tree);
    let mut seen: HashSet<String> = HashSet::new();
    let mut items = Vec::new();

    for row in rows_root.select(sel("tr.tm-row-selectable", &ROW)) {
        let Some((_, slug)) = extract_asset_link(row, &[prefix]) else {
            continue;
        };
        if !seen.insert(slug.clone()) {
            continue;
        }
        let assigned_raw = {
            let direct = extract_attr(row, "data-assigned-to");
            if direct.is_empty() {
                row.select(sel("[data-assigned-to]", &ASSIGNED_ATTR))
                    .next()
                    .map(|el| extract_attr(el, "data-assigned-to"))
                    .unwrap_or_default()
            } else {
                direct
            }
        };
        let assigned_node = row.select(sel(".js-assigned-to", &ASSIGNED_NODE)).next();
        let mut assigned_name = names
            .get(&assigned_raw)
            .cloned()
            .or_else(|| assigned_node.map(extract_words))
            .filter(|s| !s.is_empty());
        if category == AssetCategory::Gifts && assigned_node.is_some() && assigned_name.is_none() {
            assigned_name = Some("Wallet".to_string());
        }
        let name = account_name(row, &slug, category);
        let image_url = if category == AssetCategory::Gifts {
            extract_image(row)
        } else {
            None
        };
        items.push(MyAsset {
            item_type: item_type.to_string(),
            slug,
            name,
            description: row
                .select(sel(".table-cell-desc", &DESC))
                .next()
                .map(extract_words)
                .filter(|s| !s.is_empty()),
            image_url,
            assigned_to: if assigned_raw.is_empty() {
                None
            } else {
                Some(assigned_raw)
            },
            assigned_name,
        });
    }

    let total = tab_total(&tree, item_type, false).unwrap_or(items.len());
    (items, total)
}

fn is_activity_label(value: &str) -> bool {
    let lowered = value.to_lowercase();
    for prefix in ["now", "today", "yesterday", "last seen"] {
        if lowered == prefix
            || lowered
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.starts_with(|c: char| !c.is_alphanumeric()))
        {
            return true;
        }
    }
    let mut parts = lowered.split_whitespace();
    if let (Some(num), Some(_unit), Some(ago)) = (parts.next(), parts.next(), parts.next()) {
        if num.bytes().all(|b| b.is_ascii_digit()) && ago == "ago" {
            return true;
        }
    }
    false
}

/// Read authenticated Fragment sessions while separating location from timestamps.
pub fn parse_sessions(html: &str) -> Vec<SessionInfo> {
    static VAL_PRIMARY: OnceLock<Selector> = OnceLock::new();
    static VAL_FALLBACK: OnceLock<Selector> = OnceLock::new();
    static SESSION_ATTR: OnceLock<Selector> = OnceLock::new();
    static DESC_COL: OnceLock<Selector> = OnceLock::new();
    static TIME: OnceLock<Selector> = OnceLock::new();
    static STATUS: OnceLock<Selector> = OnceLock::new();

    let tree = parse_html_fragment(html);
    let mut sessions = Vec::new();
    for row in data_rows(&tree) {
        let device = first_match(
            row,
            &[
                sel(".table-cell-value.tm-value", &VAL_PRIMARY),
                sel(".table-cell-value", &VAL_FALLBACK),
            ],
        )
        .map(extract_words)
        .unwrap_or_default();
        let session_id = {
            let direct = extract_attr(row, "data-session-id");
            if direct.is_empty() {
                row.select(sel("[data-session-id]", &SESSION_ATTR))
                    .next()
                    .map(|el| extract_attr(el, "data-session-id"))
                    .unwrap_or_default()
            } else {
                direct
            }
        };
        if device.is_empty() && session_id.is_empty() {
            continue;
        }
        let mut location = String::new();
        for node in row.select(sel(".table-cell-desc-col", &DESC_COL)) {
            let value = extract_words(node);
            if value.is_empty() || node.select(sel("time", &TIME)).next().is_some() {
                continue;
            }
            if is_activity_label(&value) {
                continue;
            }
            location = value;
            break;
        }
        let status = row
            .select(sel("[class*=\"tm-status-\"]", &STATUS))
            .next()
            .map(extract_status)
            .unwrap_or_default();
        let is_current = status.to_lowercase().contains("current");
        let date = extract_date(row).or_else(|| {
            if is_current {
                Some("now".to_string())
            } else {
                None
            }
        });
        sessions.push(SessionInfo {
            session_id,
            device,
            location,
            date,
            is_current,
        });
    }
    sessions
}

/// Merge desktop and popup gift filters instead of overwriting richer entries.
pub fn parse_gift_filters(html: &str) -> (Vec<GiftCollection>, Vec<GiftAttributeCategory>) {
    static COLLECTION: OnceLock<Selector> = OnceLock::new();
    static MAIN_NAME: OnceLock<Selector> = OnceLock::new();
    static POPUP_NAME: OnceLock<Selector> = OnceLock::new();
    static MAIN_COUNT: OnceLock<Selector> = OnceLock::new();
    static POPUP_DESC: OnceLock<Selector> = OnceLock::new();
    static POPUP_COUNT: OnceLock<Selector> = OnceLock::new();
    static FILTER_CNT: OnceLock<Selector> = OnceLock::new();
    static ATTR_BOX: OnceLock<Selector> = OnceLock::new();
    static ATTR_ITEM: OnceLock<Selector> = OnceLock::new();

    let tree = parse_html_fragment(html);
    let mut collection_order: Vec<String> = Vec::new();
    let mut collections: HashMap<String, GiftCollection> = HashMap::new();

    for node in tree.select(sel("a.js-choose-collection-item[data-value]", &COLLECTION)) {
        let slug = extract_attr(node, "data-value");
        if slug.is_empty() {
            continue;
        }
        let keywords = extract_attr(node, "data-keywords");
        let name = if keywords.is_empty() {
            first_match(
                node,
                &[
                    sel(".tm-main-filters-name", &MAIN_NAME),
                    sel(".tm-popup-filters-name", &POPUP_NAME),
                ],
            )
            .map(extract_words)
            .unwrap_or_default()
        } else {
            keywords
        };
        let count = first_match(
            node,
            &[
                sel(".tm-main-filters-count", &MAIN_COUNT),
                sel(".tm-popup-filters-desc", &POPUP_DESC),
            ],
        )
        .map(|el| parse_count(&extract_words(el)))
        .unwrap_or(0);
        let image_url = extract_image(node);

        if let Some(prev) = collections.get_mut(&slug) {
            if prev.name.is_empty() {
                prev.name = name;
            }
            prev.count = prev.count.max(count);
            if prev.image_url.is_none() {
                prev.image_url = image_url;
            }
        } else {
            collection_order.push(slug.clone());
            collections.insert(
                slug.clone(),
                GiftCollection {
                    slug,
                    name,
                    count,
                    image_url,
                },
            );
        }
    }

    let mut category_order: Vec<String> = Vec::new();
    let mut categories: HashMap<String, GiftAttributeCategory> = HashMap::new();

    let attr_item_sel = sel(".js-attribute-item", &ATTR_ITEM);
    for box_el in tree.select(sel(".js-attribute[data-field]", &ATTR_BOX)) {
        let field = extract_attr(box_el, "data-field");
        if field.is_empty() {
            continue;
        }
        let fallback = field
            .strip_prefix("attr[")
            .and_then(|s| s.strip_suffix(']'))
            .unwrap_or(&field)
            .to_string();

        // Extract category header name/count ignoring nested `.js-attribute-item` nodes.
        let mut header_name = String::new();
        for candidate in [
            sel(".tm-main-filters-name", &MAIN_NAME),
            sel(".tm-popup-filters-name", &POPUP_NAME),
        ] {
            if let Some(node) = box_el
                .select(candidate)
                .find(|el| !is_inside(*el, attr_item_sel))
            {
                let text = extract_words(node);
                if !text.is_empty() {
                    header_name = text;
                    break;
                }
            }
        }
        if header_name.is_empty() {
            header_name = fallback.clone();
        }

        let mut total = 0;
        for candidate in [
            sel(".js-filter-cnt", &FILTER_CNT),
            sel(".tm-main-filters-count", &MAIN_COUNT),
            sel(".tm-popup-filters-count", &POPUP_COUNT),
        ] {
            if let Some(node) = box_el
                .select(candidate)
                .find(|el| !is_inside(*el, attr_item_sel))
            {
                total = parse_count(&extract_words(node));
                break;
            }
        }

        let category = if let Some(existing) = categories.get_mut(&field) {
            if existing.name.is_empty() || existing.name == fallback {
                existing.name = header_name;
            }
            existing.total_count = existing.total_count.max(total);
            existing
        } else {
            category_order.push(field.clone());
            categories
                .entry(field.clone())
                .or_insert_with(|| GiftAttributeCategory {
                    field,
                    name: header_name,
                    total_count: total,
                    items: Vec::new(),
                })
        };

        let mut value_index: HashMap<String, usize> = category
            .items
            .iter()
            .enumerate()
            .map(|(i, item)| (item.value.clone(), i))
            .collect();

        static ATTR_ITEM_VAL: OnceLock<Selector> = OnceLock::new();
        for node in box_el.select(sel(".js-attribute-item[data-value]", &ATTR_ITEM_VAL)) {
            let value = extract_attr(node, "data-value");
            if value.is_empty() {
                continue;
            }
            let keywords = extract_attr(node, "data-keywords");
            let name = if keywords.is_empty() {
                first_match(
                    node,
                    &[
                        sel(".tm-main-filters-name", &MAIN_NAME),
                        sel(".tm-popup-filters-name", &POPUP_NAME),
                    ],
                )
                .map(extract_words)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| value.clone())
            } else {
                keywords
            };
            let count = first_match(
                node,
                &[
                    sel(".tm-main-filters-count", &MAIN_COUNT),
                    sel(".tm-popup-filters-desc", &POPUP_DESC),
                ],
            )
            .map(|el| parse_count(&extract_words(el)))
            .unwrap_or(0);
            let image_url = extract_image(node);

            if let Some(&idx) = value_index.get(&value) {
                let prev = &mut category.items[idx];
                if prev.name.is_empty() || prev.name == prev.value {
                    prev.name = name;
                }
                prev.count = prev.count.max(count);
                if prev.image_url.is_none() {
                    prev.image_url = image_url;
                }
            } else {
                let idx = category.items.len();
                value_index.insert(value.clone(), idx);
                category.items.push(GiftAttributeValue {
                    name,
                    value,
                    count,
                    image_url,
                });
            }
        }
    }

    let ordered_collections = collection_order
        .into_iter()
        .filter_map(|k| collections.remove(&k))
        .collect();
    let ordered_categories = category_order
        .into_iter()
        .filter_map(|k| categories.remove(&k))
        .collect();
    (ordered_collections, ordered_categories)
}

fn is_inside(el: ElementRef<'_>, ancestor_sel: &Selector) -> bool {
    let mut current = el.parent();
    while let Some(node) = current {
        if let Some(parent_el) = ElementRef::wrap(node) {
            if ancestor_sel.matches(&parent_el) {
                return true;
            }
            current = parent_el.parent();
        } else {
            break;
        }
    }
    false
}

fn extract_auction_end(html: &str) -> Option<String> {
    static TIMER: OnceLock<Selector> = OnceLock::new();
    let tree = parse_html_fragment(html);
    tree.select(sel(".tm-countdown-timer[datetime]", &TIMER))
        .next()
        .map(|el| extract_attr(el, "datetime"))
        .filter(|s| !s.is_empty())
}

fn extract_purchased_date(html: &str) -> Option<String> {
    static TIME: OnceLock<Selector> = OnceLock::new();
    let tree = parse_html_fragment(html);
    for time in tree.select(sel("time[datetime]", &TIME)) {
        for prev in time.prev_siblings() {
            match prev.value() {
                Node::Text(text) => {
                    let trimmed = text.trim_end_matches(is_space);
                    if trimmed.is_empty() {
                        continue;
                    }
                    if trimmed.ends_with("Purchased on") {
                        let dt = extract_attr(time, "datetime");
                        if !dt.is_empty() {
                            return Some(dt);
                        }
                    }
                    break;
                }
                Node::Element(_) => {
                    if let Some(el) = ElementRef::wrap(prev) {
                        let words = extract_words(el);
                        if words.is_empty() {
                            continue;
                        }
                        if words.ends_with("Purchased on") {
                            let dt = extract_attr(time, "datetime");
                            if !dt.is_empty() {
                                return Some(dt);
                            }
                        }
                    }
                    break;
                }
                _ => {}
            }
        }
    }
    None
}

fn extract_gift_media(html: &str) -> (Option<String>, Option<String>) {
    static IMG: OnceLock<Selector> = OnceLock::new();
    static SRCSET: OnceLock<Selector> = OnceLock::new();

    let tree = parse_html_fragment(html);
    let image_url = tree
        .select(sel("img[src]", &IMG))
        .map(|el| extract_attr(el, "src"))
        .find(|src| src.starts_with("https://nft.fragment.com/gift/"));

    let mut sticker_url = None;
    for el in tree.select(sel("source[srcset], img[srcset]", &SRCSET)) {
        let srcset = extract_attr(el, "srcset");
        for entry in srcset.split(',') {
            if let Some(url) = entry.split_whitespace().next() {
                if url.starts_with("https://nft.fragment.com/gift/") && url.ends_with(".tgs") {
                    sticker_url = Some(url.to_string());
                    break;
                }
            }
        }
        if sticker_url.is_some() {
            break;
        }
    }
    (image_url, sticker_url)
}

// ---------------------------------------------------------------------------
// CatalogClient built over the shared Transport trait
// ---------------------------------------------------------------------------

/// High-level typed marketplace and history client backed by [`Transport`].
pub struct CatalogClient<'a, T: Transport> {
    transport: &'a T,
}

impl<'a, T: Transport> CatalogClient<'a, T> {
    pub fn new(transport: &'a T) -> Self {
        Self { transport }
    }

    fn fetch_page(&self, path: &str) -> Result<(String, Value)> {
        let raw = self.transport.get(path)?;
        parse_page_response(&raw)
    }

    fn call_api(
        &self,
        page: &str,
        method: &str,
        fields: &[(&str, String)],
    ) -> Result<serde_json::Map<String, Value>> {
        let value = self.transport.api(page, method, fields)?;
        Ok(check_api_error(&value)?.clone())
    }

    fn search_raw(
        &self,
        kind: &str,
        page: &str,
        query: &str,
        sort: Option<crate::models::ListingSort>,
        filter: Option<crate::models::ListingFilter>,
        extra: Vec<(&str, String)>,
    ) -> Result<(serde_json::Map<String, Value>, String)> {
        let mut fields = vec![("type", kind.to_string()), ("query", query.to_string())];
        if let Some(sort) = sort {
            fields.push(("sort", sort.as_str().to_string()));
        }
        if let Some(filter) = filter {
            fields.push(("filter", filter.as_str().to_string()));
        }
        fields.extend(extra);
        let obj = self.call_api(page, "searchAuctions", &fields)?;
        let html = extract_search_html(&obj);
        Ok((obj, html))
    }

    /// Search username listings.
    pub fn search_usernames(&self, query: &SearchQuery) -> Result<UsernamesResult> {
        let mut extra = Vec::new();
        if let Some(offset) = &query.offset_id {
            extra.push(("offset_id", offset.clone()));
        }
        let (obj, html) = self.search_raw(
            "usernames",
            "/",
            &query.query,
            query.sort,
            query.filter,
            extra,
        )?;
        let cursor = api_next_offset_str(&obj).or_else(|| parse_listing_offset(&html, ""));
        Ok(UsernamesResult {
            items: parse_auction_rows(&html, &["username", "number"]),
            next_offset_id: cursor,
        })
    }

    /// Search anonymous-number listings.
    pub fn search_numbers(&self, query: &SearchQuery) -> Result<NumbersResult> {
        let mut extra = Vec::new();
        if let Some(offset) = &query.offset_id {
            extra.push(("offset_id", offset.clone()));
        }
        let (obj, html) = self.search_raw(
            "numbers",
            "/numbers",
            &query.query,
            query.sort,
            query.filter,
            extra,
        )?;
        let cursor = api_next_offset_str(&obj).or_else(|| parse_listing_offset(&html, ""));
        Ok(NumbersResult {
            items: parse_auction_rows(&html, &["username", "number"]),
            next_offset_id: cursor,
        })
    }

    /// Search collectible gift listings with JSON-encoded trait arrays.
    pub fn search_gifts(&self, query: &GiftSearchQuery) -> Result<GiftsResult> {
        let mut extra = Vec::new();
        if let Some(collection) = &query.collection {
            extra.push(("collection", collection.clone()));
        }
        if let Some(view) = query.view {
            extra.push(("view", view.as_str().to_string()));
        }
        if let Some(offset) = query.offset {
            extra.push(("offset_id", offset.to_string()));
        }
        let mut normalized_attrs: BTreeMap<String, String> = BTreeMap::new();
        for (field, values) in &query.attr {
            let name = normalize_attr_name(field)?;
            let encoded = serde_json::to_string(values).map_err(|_| Error::Invalid)?;
            normalized_attrs.insert(format!("attr[{name}]"), encoded);
        }
        for (k, v) in &normalized_attrs {
            extra.push((k.as_str(), v.clone()));
        }
        let (obj, html) = self.search_raw(
            "gifts",
            "/gifts",
            &query.query,
            query.sort,
            query.filter,
            extra,
        )?;
        let (items, mut cursor) = parse_gift_items(&html);
        if let Some(api_cursor) = parse_u64_cursor(obj.get("next_offset_id")) {
            cursor = Some(api_cursor);
        }
        Ok(GiftsResult {
            items,
            next_offset: cursor,
        })
    }

    /// Read available gift collections and trait categories.
    pub fn get_gift_filters(&self, collection: Option<&str>) -> Result<GiftFiltersInfo> {
        let path = match collection.filter(|s| !s.is_empty()) {
            Some(slug) => format!("/gifts/{}", percent_encode_segment(slug)),
            None => "/gifts".to_string(),
        };
        let (html, _) = self.fetch_page(&path)?;
        let (collections, attributes) = parse_gift_filters(&html);
        Ok(GiftFiltersInfo {
            collections,
            attributes,
        })
    }

    /// Paginate username listings with a repeated-cursor guard and optional cap.
    pub fn collect_usernames(
        &self,
        query: &SearchQuery,
        limit: Option<usize>,
    ) -> Result<Vec<ListingItem>> {
        collect_paginated(query.offset_id.clone(), limit, |offset| {
            let mut page_query = query.clone();
            page_query.offset_id = offset;
            let page = self.search_usernames(&page_query)?;
            Ok((page.items, page.next_offset_id))
        })
    }

    /// Paginate anonymous-number listings with a repeated-cursor guard and optional cap.
    pub fn collect_numbers(
        &self,
        query: &SearchQuery,
        limit: Option<usize>,
    ) -> Result<Vec<ListingItem>> {
        collect_paginated(query.offset_id.clone(), limit, |offset| {
            let mut page_query = query.clone();
            page_query.offset_id = offset;
            let page = self.search_numbers(&page_query)?;
            Ok((page.items, page.next_offset_id))
        })
    }

    /// Paginate collectible gift listings while retaining collection, view, and traits.
    pub fn collect_gifts(
        &self,
        query: &GiftSearchQuery,
        limit: Option<usize>,
    ) -> Result<Vec<ListingItem>> {
        let mut results = Vec::new();
        let mut remaining = limit;
        let mut offset = query.offset;
        let mut seen: HashSet<u64> = HashSet::new();
        if let Some(initial) = offset {
            seen.insert(initial);
        }
        while remaining != Some(0) {
            let mut page_query = query.clone();
            page_query.offset = offset;
            let page = self.search_gifts(&page_query)?;
            for item in page.items {
                results.push(item);
                if let Some(rem) = remaining.as_mut() {
                    *rem -= 1;
                    if *rem == 0 {
                        return Ok(results);
                    }
                }
            }
            match page.next_offset {
                None | Some(0) => return Ok(results),
                Some(next) => {
                    if !seen.insert(next) {
                        return Err(Error::Duplicate);
                    }
                    offset = Some(next);
                }
            }
        }
        Ok(results)
    }

    fn fetch_item_info(
        &self,
        item_type: ItemType,
        slug: &str,
    ) -> Result<(ItemInfo, String, Value)> {
        let path = build_item_path(item_type, slug)?;
        let (html, state) = self.fetch_page(&path)?;
        let (bid_history, bid_history_next_offset) = parse_bid_history(&html);
        let (owner_history, owner_history_next_offset) = parse_owner_history(&html);
        let (offer_history, offer_history_next_offset) = parse_offer_history(&html);
        let item = ItemInfo {
            status: parse_item_status(&html),
            item_type,
            gram_rate: state_ton_rate(&state),
            auction: Some(parse_auction_info(&html)),
            auction_end: extract_auction_end(&html),
            owner_wallet: parse_sold_owner(&html),
            purchased_date: extract_purchased_date(&html),
            bid_history,
            owner_history,
            offer_history,
            bid_history_next_offset,
            owner_history_next_offset,
            offer_history_next_offset,
        };
        Ok((item, html, state))
    }

    /// Read username details and inline history.
    pub fn get_username_info(&self, username: &str) -> Result<UsernameInfo> {
        let (item, _, state) = self.fetch_item_info(ItemType::Username, username)?;
        let resolved = state_str(&state, "username")
            .unwrap_or_else(|| username.trim().trim_start_matches('@'))
            .to_string();
        Ok(UsernameInfo {
            username: resolved,
            item,
        })
    }

    /// Read anonymous-number details and inline history.
    pub fn get_number_info(&self, number: &str) -> Result<NumberInfo> {
        let clean = normalize_number_slug(number);
        let (item, html, state) = self.fetch_item_info(ItemType::Number, &clean)?;
        let resolved = state_str(&state, "username").unwrap_or(&clean).to_string();
        let display_number = state_str(&state, "itemTitle")
            .map(str::to_string)
            .unwrap_or_else(|| format!("+{clean}"));
        let restricted = html.contains("tm-status-restricted");
        Ok(NumberInfo {
            number: resolved,
            display_number,
            restricted,
            item,
        })
    }

    /// Read collectible gift details, attributes, issuance, media, and inline history.
    pub fn get_gift_info(&self, slug: &str) -> Result<GiftInfo> {
        let (item, html, state) = self.fetch_item_info(ItemType::Gift, slug)?;
        let (image_url, sticker_url) = extract_gift_media(&html);
        let resolved_slug = state_str(&state, "username").unwrap_or(slug).to_string();
        let name = state_str(&state, "itemTitle").unwrap_or(slug).to_string();
        Ok(GiftInfo {
            slug: resolved_slug,
            name,
            image_url,
            sticker_url,
            attributes: parse_gift_attributes(&html),
            issued: parse_gift_issued(&html),
            item,
        })
    }

    fn fetch_orders_raw(
        &self,
        method: &str,
        item_type: ItemType,
        slug: &str,
        offset_id: &str,
    ) -> Result<Value> {
        let page = build_item_path(item_type, slug)?;
        let fields = [
            ("type", item_type.as_u8().to_string()),
            ("username", slug.to_string()),
            ("offset_id", offset_id.to_string()),
        ];
        let value = self.transport.api(&page, method, &fields)?;
        check_api_error(&value)?;
        Ok(value)
    }

    /// Load additional raw bid history JSON.
    pub fn get_orders_history(
        &self,
        item_type: ItemType,
        slug: &str,
        offset_id: &str,
    ) -> Result<Value> {
        self.fetch_orders_raw("getOrdersHistory", item_type, slug, offset_id)
    }

    /// Load additional raw ownership history JSON.
    pub fn get_owners_history(
        &self,
        item_type: ItemType,
        slug: &str,
        offset_id: &str,
    ) -> Result<Value> {
        self.fetch_orders_raw("getOwnersHistory", item_type, slug, offset_id)
    }

    /// Load additional raw offer history JSON.
    pub fn get_offers_history(
        &self,
        item_type: ItemType,
        slug: &str,
        offset_id: &str,
    ) -> Result<Value> {
        self.fetch_orders_raw("getOffersHistory", item_type, slug, offset_id)
    }

    fn parse_history_api_page(
        &self,
        method: &str,
        section_title: &str,
        marker_class: &str,
        item_type: ItemType,
        slug: &str,
        offset_id: &str,
    ) -> Result<(String, Option<String>)> {
        let value = self.fetch_orders_raw(method, item_type, slug, offset_id)?;
        let obj = value.as_object().ok_or(Error::Api)?;
        let raw_html = extract_search_html(obj);
        let api_cursor = api_next_offset_str(obj);
        let wrapped = if contains_tag_ascii_ci(&raw_html, "section")
            || contains_tag_ascii_ci(&raw_html, "h2")
            || contains_tag_ascii_ci(&raw_html, "h3")
        {
            raw_html
        } else {
            format!("<section><h3>{section_title}</h3><table>{raw_html}</table><a class=\"{marker_class}\"></a></section>")
        };
        Ok((wrapped, api_cursor))
    }

    /// Load and parse additional bid history entries.
    pub fn get_orders_history_page(
        &self,
        item_type: ItemType,
        slug: &str,
        offset_id: &str,
    ) -> Result<HistoryPage<BidHistoryEntry>> {
        let (html, api_cursor) = self.parse_history_api_page(
            "getOrdersHistory",
            "Bid History",
            "js-load-more-orders",
            item_type,
            slug,
            offset_id,
        )?;
        let (items, html_cursor) = parse_bid_history(&html);
        Ok(HistoryPage {
            items,
            next_offset_id: api_cursor.or(html_cursor),
        })
    }

    /// Load and parse additional ownership history entries.
    pub fn get_owners_history_page(
        &self,
        item_type: ItemType,
        slug: &str,
        offset_id: &str,
    ) -> Result<HistoryPage<OwnerHistoryEntry>> {
        let (html, api_cursor) = self.parse_history_api_page(
            "getOwnersHistory",
            "Ownership History",
            "js-load-more-owners",
            item_type,
            slug,
            offset_id,
        )?;
        let (items, html_cursor) = parse_owner_history(&html);
        Ok(HistoryPage {
            items,
            next_offset_id: api_cursor.or(html_cursor),
        })
    }

    /// Load and parse additional offer history entries.
    pub fn get_offers_history_page(
        &self,
        item_type: ItemType,
        slug: &str,
        offset_id: &str,
    ) -> Result<HistoryPage<OfferHistoryEntry>> {
        let (html, api_cursor) = self.parse_history_api_page(
            "getOffersHistory",
            "Latest Offers",
            "js-load-more-offers",
            item_type,
            slug,
            offset_id,
        )?;
        let (items, html_cursor) = parse_offer_history(&html);
        Ok(HistoryPage {
            items,
            next_offset_id: api_cursor.or(html_cursor),
        })
    }

    fn history_fragments(
        &self,
        page_path: &str,
        initial_html: &str,
        initial_state: &Value,
        method: &str,
        pager: &str,
    ) -> Result<Vec<String>> {
        let mut fragments = vec![initial_html.to_string()];
        let kind = state_str(initial_state, "type").unwrap_or("").to_string();
        let mut seen = HashSet::new();
        let mut offset = next_page_cursor(parse_listing_offset(initial_html, pager), &mut seen)?;
        while let Some(current_offset) = offset {
            let page = self.call_api(
                page_path,
                method,
                &[("type", kind.clone()), ("offset_id", current_offset)],
            )?;
            let body = page.get("body").and_then(Value::as_str).ok_or(Error::Api)?;
            let foot = match page.get("foot") {
                None | Some(Value::Null) | Some(Value::Bool(false)) => "",
                Some(Value::String(s)) => s.as_str(),
                _ => return Err(Error::Api),
            };
            fragments.push(body.to_string());
            offset = next_page_cursor(parse_listing_offset(foot, pager), &mut seen)?;
        }
        Ok(fragments)
    }

    /// Read all pages of authenticated bids for a category.
    pub fn get_my_bids(&self, category: AssetCategory, sort: HistorySort) -> Result<MyBidsResult> {
        let qs = encode_query(&[("type", category.as_str()), ("sort", sort.as_str())]);
        let path = format!("/my/bids?{qs}");
        let (html, state) = self.fetch_page(&path)?;
        let fragments =
            self.history_fragments(&path, &html, &state, "getBidsHistory", ".js-load-more-bids")?;
        let mut items = Vec::new();
        let mut total = 0usize;
        for fragment in fragments {
            let (page_items, page_total) = parse_my_bids(&fragment, category);
            items.extend(page_items);
            total = total.max(page_total);
        }
        Ok(MyBidsResult {
            total_count: total.max(items.len()),
            items,
            gram_rate: state_ton_rate(&state),
        })
    }

    /// Read all pages of authenticated owned assets for a category.
    pub fn get_my_assets(&self, category: AssetCategory) -> Result<MyAssetsResult> {
        let page_path = "/my/assets";
        let (html, state) = self.fetch_page(page_path)?;
        let mut offset = "0".to_string();
        let mut seen_offsets: HashSet<String> = HashSet::from([offset.clone()]);
        let mut fragments = Vec::new();

        loop {
            let page = self.call_api(
                page_path,
                "getAssetsList",
                &[
                    ("type", category.item_type().as_u8().to_string()),
                    ("offset_id", offset.clone()),
                ],
            )?;
            let rows = page
                .get("items")
                .and_then(Value::as_array)
                .ok_or(Error::Api)?;
            for row in rows {
                let row_html = row
                    .as_object()
                    .and_then(|o| o.get("html"))
                    .and_then(Value::as_str)
                    .ok_or(Error::Api)?;
                fragments.push(row_html.to_string());
            }
            let next_offset = match page.get("next_offset_id") {
                None | Some(Value::Null) | Some(Value::Bool(false)) => break,
                Some(Value::String(s)) if s.is_empty() || s == "0" => break,
                Some(Value::Number(n)) if n.as_u64() == Some(0) => break,
                Some(Value::String(s)) => s.clone(),
                Some(Value::Number(n)) => n.to_string(),
                _ => return Err(Error::Api),
            };
            if !seen_offsets.insert(next_offset.clone()) {
                return Err(Error::Duplicate);
            }
            offset = next_offset;
        }

        let joined = fragments.concat();
        let has_fragments = !fragments.is_empty();
        let (items, total) = parse_my_assets(
            &html,
            category,
            if has_fragments {
                Some(joined.as_str())
            } else {
                None
            },
        );
        let total_count = if has_fragments {
            total.max(items.len())
        } else {
            total
        };
        Ok(MyAssetsResult {
            items,
            total_count,
            gram_rate: state_ton_rate(&state),
        })
    }

    /// Read available Telegram assignment destinations for an owned asset.
    pub fn get_assign_accounts(
        &self,
        item_type: ItemType,
        slug: &str,
    ) -> Result<AssignAccountsResult> {
        let path = build_item_path(item_type, slug)?;
        let (html, _) = self.fetch_page(&path)?;
        let (accounts, can_disable) = parse_assign_accounts(&html);
        Ok(AssignAccountsResult {
            accounts,
            can_disable,
        })
    }

    fn set_subscription(
        &self,
        item_type: ItemType,
        slug: &str,
        subscribed: bool,
    ) -> Result<SubscriptionResult> {
        let path = build_item_path(item_type, slug)?;
        let method = if subscribed {
            "subscribe"
        } else {
            "unsubscribe"
        };
        let obj = self.call_api(
            &path,
            method,
            &[
                ("type", item_type.as_u8().to_string()),
                ("username", slug.to_string()),
            ],
        )?;
        let ok = obj.get("ok").and_then(Value::as_bool).unwrap_or(true);
        Ok(SubscriptionResult {
            ok,
            subscribed,
            item_type,
            slug: slug.to_string(),
        })
    }

    /// Subscribe to auction updates for an item.
    pub fn subscribe_to_item(&self, item_type: ItemType, slug: &str) -> Result<SubscriptionResult> {
        self.set_subscription(item_type, slug, true)
    }

    /// Unsubscribe from auction updates for an item.
    pub fn unsubscribe_from_item(
        &self,
        item_type: ItemType,
        slug: &str,
    ) -> Result<SubscriptionResult> {
        self.set_subscription(item_type, slug, false)
    }

    /// Read account Stars transaction history.
    pub fn get_stars_history(&self, sort: HistorySort) -> Result<Vec<StarsTransaction>> {
        let path = format!(
            "/stars/history?{}",
            encode_query(&[("sort", sort.as_str())])
        );
        let (html, _) = self.fetch_page(&path)?;
        Ok(parse_stars_history(&html))
    }

    /// Read all pages of account Premium transaction history.
    pub fn get_premium_history(&self, sort: HistorySort) -> Result<Vec<PremiumTransaction>> {
        let path = format!(
            "/premium/history?{}",
            encode_query(&[("sort", sort.as_str())])
        );
        let (html, state) = self.fetch_page(&path)?;
        let fragments = self.history_fragments(
            &path,
            &html,
            &state,
            "getPremiumHistory",
            ".js-load-more-rows",
        )?;
        let mut items = Vec::new();
        for fragment in fragments {
            items.extend(parse_premium_history(&fragment));
        }
        Ok(items)
    }

    /// Read account Ads top-up transaction history.
    pub fn get_topup_history(&self, sort: HistorySort) -> Result<Vec<TopupTransaction>> {
        let path = format!(
            "/ads/history?{}",
            encode_query(&[("type", "topup"), ("sort", sort.as_str())])
        );
        let (html, _) = self.fetch_page(&path)?;
        Ok(parse_topup_history(&html))
    }

    /// Read authenticated profile details and verification statuses.
    pub fn get_profile(&self) -> Result<ProfileInfo> {
        let html = self.transport.get("/my/profile")?;
        Ok(parse_profile(&html))
    }

    /// Read authenticated Fragment sessions.
    pub fn get_sessions(&self) -> Result<Vec<SessionInfo>> {
        let (html, _) = self.fetch_page("/my/sessions")?;
        Ok(parse_sessions(&html))
    }

    /// Quote a Stars package quantity without rounding native TON precision.
    pub fn get_stars_price(&self, quantity: u64) -> Result<StarsPrice> {
        if !(STARS_PURCHASE_MIN..=STARS_PURCHASE_MAX).contains(&quantity) {
            return Err(Error::Invalid);
        }
        let obj = self.call_api(
            "/stars/buy",
            "updateStarsPrices",
            &[
                ("stars", "0".to_string()),
                ("quantity", quantity.to_string()),
            ],
        )?;
        let cur_price = obj.get("cur_price").and_then(Value::as_str).unwrap_or("");
        let (native, usd) = parse_stars_price_from_html(cur_price);
        let gram_price = native.ok_or(Error::Api)?;
        Ok(StarsPrice {
            stars: quantity,
            gram_price,
            usd_price: usd.unwrap_or_else(|| "0".to_string()),
        })
    }

    /// Read available Stars package prices.
    pub fn get_stars_prices(&self) -> Result<StarsPrices> {
        let (html, state) = self.fetch_page("/stars/buy")?;
        Ok(StarsPrices {
            packages: parse_stars_packages(&html),
            gram_rate: state_ton_rate(&state),
        })
    }

    /// Read available Premium duration prices.
    pub fn get_premium_prices(&self) -> Result<PremiumPrices> {
        let (html, state) = self.fetch_page("/premium/gift")?;
        Ok(PremiumPrices {
            options: parse_premium_options(&html),
            gram_rate: state_ton_rate(&state),
        })
    }
}

fn collect_paginated<F>(
    initial_offset: Option<String>,
    limit: Option<usize>,
    mut fetch: F,
) -> Result<Vec<ListingItem>>
where
    F: FnMut(Option<String>) -> Result<(Vec<ListingItem>, Option<String>)>,
{
    let mut results = Vec::new();
    let mut remaining = limit;
    let mut offset = initial_offset;
    let mut seen: HashSet<String> = HashSet::new();
    if let Some(ref initial) = offset {
        seen.insert(initial.clone());
    }
    while remaining != Some(0) {
        let (items, following) = fetch(offset)?;
        for item in items {
            results.push(item);
            if let Some(rem) = remaining.as_mut() {
                *rem -= 1;
                if *rem == 0 {
                    return Ok(results);
                }
            }
        }
        offset = next_page_cursor(following, &mut seen)?;
        if offset.is_none() {
            return Ok(results);
        }
    }
    Ok(results)
}
