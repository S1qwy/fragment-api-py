//! Typed models for Fragment marketplace listings, item details, filters,
//! ownership, bids, and history.

use std::collections::BTreeMap;
use std::fmt;

use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{Error, Result};

/// Numeric item categories used by Fragment marketplace endpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum ItemType {
    Username = 1,
    Number = 3,
    Gift = 5,
}

impl ItemType {
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    pub const fn url_prefix(self) -> &'static str {
        match self {
            Self::Username => "username",
            Self::Number => "number",
            Self::Gift => "gift",
        }
    }

    pub fn from_u8(value: u8) -> Result<Self> {
        match value {
            1 => Ok(Self::Username),
            3 => Ok(Self::Number),
            5 => Ok(Self::Gift),
            _ => Err(Error::Invalid),
        }
    }
}

impl TryFrom<u8> for ItemType {
    type Error = Error;

    fn try_from(value: u8) -> Result<Self> {
        Self::from_u8(value)
    }
}

impl Serialize for ItemType {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_u8(self.as_u8())
    }
}

impl<'de> Deserialize<'de> for ItemType {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        struct ItemTypeVisitor;

        impl Visitor<'_> for ItemTypeVisitor {
            type Value = ItemType;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a Fragment item type integer (1, 3, or 5)")
            }

            fn visit_u64<E: de::Error>(self, value: u64) -> std::result::Result<Self::Value, E> {
                u8::try_from(value)
                    .ok()
                    .and_then(|v| ItemType::from_u8(v).ok())
                    .ok_or_else(|| E::custom(format!("invalid item type: {value}")))
            }

            fn visit_i64<E: de::Error>(self, value: i64) -> std::result::Result<Self::Value, E> {
                u8::try_from(value)
                    .ok()
                    .and_then(|v| ItemType::from_u8(v).ok())
                    .ok_or_else(|| E::custom(format!("invalid item type: {value}")))
            }
        }

        deserializer.deserialize_u64(ItemTypeVisitor)
    }
}

/// Plural asset categories used by account bids and owned-assets pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AssetCategory {
    Usernames,
    Numbers,
    Gifts,
}

impl AssetCategory {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Usernames => "usernames",
            Self::Numbers => "numbers",
            Self::Gifts => "gifts",
        }
    }

    pub const fn item_type(self) -> ItemType {
        match self {
            Self::Usernames => ItemType::Username,
            Self::Numbers => ItemType::Number,
            Self::Gifts => ItemType::Gift,
        }
    }

    pub const fn asset_prefix(self) -> &'static str {
        self.item_type().url_prefix()
    }
}

/// Supported marketplace sort orders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ListingSort {
    Price,
    PriceDesc,
    PriceAsc,
    Listed,
    Ending,
}

impl ListingSort {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Price => "price",
            Self::PriceDesc => "price_desc",
            Self::PriceAsc => "price_asc",
            Self::Listed => "listed",
            Self::Ending => "ending",
        }
    }
}

/// Supported marketplace listing status filters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ListingFilter {
    #[serde(rename = "")]
    All,
    Auction,
    Sale,
    Sold,
}

impl ListingFilter {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::All => "",
            Self::Auction => "auction",
            Self::Sale => "sale",
            Self::Sold => "sold",
        }
    }
}

/// Supported gift listing layouts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GiftView {
    Grid,
    List,
}

impl GiftView {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Grid => "grid",
            Self::List => "list",
        }
    }
}

/// Sort direction for account history pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HistorySort {
    Asc,
    Desc,
}

impl HistorySort {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Asc => "asc",
            Self::Desc => "desc",
        }
    }
}

/// Search parameters for username and anonymous-number listings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchQuery {
    pub query: String,
    pub sort: Option<ListingSort>,
    pub filter: Option<ListingFilter>,
    pub offset_id: Option<String>,
}

/// Search parameters for collectible gift listings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GiftSearchQuery {
    pub query: String,
    pub collection: Option<String>,
    pub sort: Option<ListingSort>,
    pub filter: Option<ListingFilter>,
    pub view: Option<GiftView>,
    pub attr: BTreeMap<String, Vec<String>>,
    pub offset: Option<u64>,
}

/// One username, number, or gift marketplace listing row/card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListingItem {
    pub slug: String,
    pub name: String,
    pub status: Option<String>,
    /// Exact decimal price text (never rounded to float).
    pub price: Option<String>,
    pub date: Option<String>,
}

/// Username listings and cursor.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsernamesResult {
    pub items: Vec<ListingItem>,
    pub next_offset_id: Option<String>,
}

/// Anonymous-number listings and cursor.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NumbersResult {
    pub items: Vec<ListingItem>,
    pub next_offset_id: Option<String>,
}

/// Gift listings and numeric cursor.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GiftsResult {
    pub items: Vec<ListingItem>,
    pub next_offset: Option<u64>,
}

/// One bid history entry.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BidHistoryEntry {
    pub price: Option<String>,
    pub date: Option<String>,
    pub wallet: Option<String>,
}

/// One ownership history entry.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnerHistoryEntry {
    /// Decimal price or the literal `"Transferred"` label.
    pub price: Option<String>,
    pub date: Option<String>,
    pub wallet: Option<String>,
}

/// One offer history entry.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OfferHistoryEntry {
    pub price: Option<String>,
    pub date: Option<String>,
    pub wallet: Option<String>,
}

/// A parsed page of public item history entries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryPage<T> {
    pub items: Vec<T>,
    pub next_offset_id: Option<String>,
}

/// Auction summary price fields.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuctionInfo {
    pub highest_bid: Option<String>,
    pub bid_step: Option<String>,
    pub minimum_bid: Option<String>,
    pub sell_price: Option<String>,
    pub buy_now_price: Option<String>,
}

/// Common item detail fields shared across usernames, numbers, and gifts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ItemInfo {
    pub status: String,
    pub item_type: ItemType,
    pub gram_rate: f64,
    pub auction: Option<AuctionInfo>,
    pub auction_end: Option<String>,
    pub owner_wallet: Option<String>,
    pub purchased_date: Option<String>,
    pub bid_history: Vec<BidHistoryEntry>,
    pub owner_history: Vec<OwnerHistoryEntry>,
    pub offer_history: Vec<OfferHistoryEntry>,
    pub bid_history_next_offset: Option<String>,
    pub owner_history_next_offset: Option<String>,
    pub offer_history_next_offset: Option<String>,
}

impl ItemInfo {
    /// Return the TON exchange rate (alias for historical `gram_rate`).
    pub fn ton_rate(&self) -> f64 {
        self.gram_rate
    }
}

/// Username item details.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsernameInfo {
    pub username: String,
    #[serde(flatten)]
    pub item: ItemInfo,
}

/// Anonymous-number item details.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NumberInfo {
    pub number: String,
    pub display_number: String,
    pub restricted: bool,
    #[serde(flatten)]
    pub item: ItemInfo,
}

/// Gift attribute and optional rarity badge.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GiftAttribute {
    pub name: String,
    pub value: String,
    pub rarity: Option<String>,
}

/// Collectible gift details.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GiftInfo {
    pub slug: String,
    pub name: String,
    pub image_url: Option<String>,
    pub sticker_url: Option<String>,
    pub attributes: Vec<GiftAttribute>,
    pub issued: Option<String>,
    #[serde(flatten)]
    pub item: ItemInfo,
}

/// Gift collection filter option.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GiftCollection {
    pub slug: String,
    pub name: String,
    pub count: u64,
    pub image_url: Option<String>,
}

/// Gift trait filter value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GiftAttributeValue {
    pub name: String,
    pub value: String,
    pub count: u64,
    pub image_url: Option<String>,
}

/// Gift trait filter category.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GiftAttributeCategory {
    pub field: String,
    pub name: String,
    pub total_count: u64,
    pub items: Vec<GiftAttributeValue>,
}

/// Available gift collections and trait categories.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GiftFiltersInfo {
    pub collections: Vec<GiftCollection>,
    pub attributes: Vec<GiftAttributeCategory>,
}

/// Stars price quote in exact decimal currency strings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StarsPrice {
    pub stars: u64,
    pub gram_price: String,
    pub usd_price: String,
}

impl StarsPrice {
    /// Return the native TON price string.
    pub fn ton_price(&self) -> &str {
        &self.gram_price
    }
}

/// Available Stars package prices.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StarsPrices {
    pub packages: Vec<StarsPrice>,
    pub gram_rate: f64,
}

impl StarsPrices {
    pub fn ton_rate(&self) -> f64 {
        self.gram_rate
    }
}

/// Premium duration price option.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PremiumPriceOption {
    pub months: u64,
    pub label: String,
    pub gram_price: String,
    pub usd_price: String,
    pub discount: Option<String>,
}

impl PremiumPriceOption {
    /// Return the native TON price string.
    pub fn ton_price(&self) -> &str {
        &self.gram_price
    }
}

/// Available Premium duration prices.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PremiumPrices {
    pub options: Vec<PremiumPriceOption>,
    pub gram_rate: f64,
}

impl PremiumPrices {
    pub fn ton_rate(&self) -> f64 {
        self.gram_rate
    }
}

/// Stars account history entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StarsTransaction {
    pub recipient: String,
    pub stars: u64,
    pub price_gram: String,
    pub date: String,
}

impl StarsTransaction {
    pub fn price_ton(&self) -> &str {
        &self.price_gram
    }
}

/// Premium account history entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PremiumTransaction {
    pub recipient: String,
    pub duration: String,
    pub price_gram: String,
    pub date: String,
}

impl PremiumTransaction {
    pub fn price_ton(&self) -> &str {
        &self.price_gram
    }
}

/// Ads top-up history entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TopupTransaction {
    pub recipient: String,
    pub amount: u64,
    pub date: String,
}

/// Authenticated account profile and connected wallet verification statuses.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileInfo {
    pub name: String,
    pub username: String,
    pub photo_url: Option<String>,
    pub wallet_address: Option<String>,
    pub wallet_label: Option<String>,
    pub identity_verified: bool,
    pub wallet_verified: bool,
}

/// Authenticated Fragment session entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionInfo {
    pub session_id: String,
    pub device: String,
    pub location: String,
    pub date: Option<String>,
    pub is_current: bool,
}

/// Authenticated bid history entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MyBid {
    pub item_type: String,
    pub slug: String,
    pub name: String,
    pub bid: f64,
    pub status: String,
    pub date: String,
    pub image_url: Option<String>,
    pub description: Option<String>,
}

/// Authenticated bids page result.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MyBidsResult {
    pub items: Vec<MyBid>,
    pub total_count: usize,
    pub gram_rate: f64,
}

impl MyBidsResult {
    pub fn ton_rate(&self) -> f64 {
        self.gram_rate
    }
}

/// Authenticated owned asset entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MyAsset {
    pub item_type: String,
    pub slug: String,
    pub name: String,
    pub description: Option<String>,
    pub image_url: Option<String>,
    pub assigned_to: Option<String>,
    pub assigned_name: Option<String>,
}

/// Authenticated owned assets result.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MyAssetsResult {
    pub items: Vec<MyAsset>,
    pub total_count: usize,
    pub gram_rate: f64,
}

impl MyAssetsResult {
    pub fn ton_rate(&self) -> f64 {
        self.gram_rate
    }
}

/// Available Telegram assignment destination.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TelegramAccount {
    pub id: String,
    pub name: String,
    #[serde(rename = "type")]
    pub account_type: String,
    pub photo_url: Option<String>,
}

/// Available assignment destinations for an owned asset.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssignAccountsResult {
    pub accounts: Vec<TelegramAccount>,
    pub can_disable: bool,
}

/// Auction notification subscription state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubscriptionResult {
    pub ok: bool,
    pub subscribed: bool,
    pub item_type: ItemType,
    pub slug: String,
}
