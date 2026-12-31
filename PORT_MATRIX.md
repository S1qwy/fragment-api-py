# Port matrix for Python v14.7.0 at 6a31633

Implemented means code exists and the area has synthetic coverage. Partial marks a different lifecycle, missing backend or untested path. No row has live verification. Public names refer to FragmentAPI/client.py and FragmentAPI/methods/*.py. The upstream Python code and MIT metadata remain unchanged.

| Python surface | Rust location | Scope and limits |
|---|---|---|
| call, aclose, has_cookies, has_ton_token, has_wallet | src/transport.rs, src/auth.rs, src/client.rs | Partial. Blocking transport, RAII cleanup, cookie validators, explicit payer instead of a stored wallet. HTTPS, redirects, proxy validation, hash recovery and network errors covered. SOCKS unavailable. |
| authenticate, refresh_cookies, from_storage, session_storage | src/auth.rs | Partial. Interactive OAuth URL and status helpers, TON proof signer interface, cookie updates, stored session and memory backend. No end-to-end Telegram interaction, automatic reauthentication, Python file or Redis adapter. |
| link_wallet, disconnect_wallet, logout, terminate_session | src/client.rs, src/auth.rs | Implemented server calls. StoredSession handles local deletion and wallet disconnect. Persistence failures and remote logout unverified. |
| get_wallet | src/wallet.rs | Partial. Address-checked TonProvider interface. No concrete network adapter, local mnemonic derivation or key custody. |
| get_stars_recipient, get_premium_recipient, get_giveaway_stars_recipient, get_giveaway_premium_recipient | src/purchases.rs | Partial. resolve returns the opaque recipient ID without profile photo or name. |
| get_stars_price, get_stars_prices, get_premium_prices, get_gateway_price | src/catalog.rs, src/purchases.rs | Implemented catalog quotes. Gateway returns JSON. Display prices are not payment inputs. |
| search_usernames, search_numbers, search_gifts, get_gift_filters, iter_usernames, iter_numbers, iter_gifts | src/catalog.rs, src/models.rs | Implemented searches and pagination. collect methods materialize results instead of async iteration. |
| get_username_info, get_number_info, get_gift_info, get_orders_history, get_owners_history, get_offers_history | src/catalog.rs | Implemented typed details and history. HTML selectors are private and brittle. |
| get_stars_history, get_premium_history, get_topup_history, get_profile, get_sessions, get_my_bids, get_my_assets | src/catalog.rs | Implemented on fixtures. No real account checks. |
| subscribe_to_item, unsubscribe_from_item, get_assign_accounts, assign_to_telegram | src/catalog.rs, src/client.rs | Partial. Assignment returns raw response. No automatic payment for paid assignment. |
| place_bid, make_offer, cancel_auction, start_auction, sell_asset | src/client.rs | Partial. Unsigned market review. Fixed price uses equal min and max. Requires a request or confirmation ID. Only bid exercised end to end with a fixture. |
| search_nft_transfer_recipient, init_nft_transfer, transfer_nft | src/client.rs | Partial. Combined gift-only preparation with matching recipient. Caller must verify ownership. No bot or broadcast. Untested server behavior. |
| get_login_code, toggle_login_codes, terminate_sessions | src/transport.rs | Excluded. No phone-code or phone-session automation. Fragment account session termination is separate. |
| purchase, giveaway_stars, giveaway_premium, recharge_ads, recharge_gateway | src/purchases.rs, src/wallet.rs | All six native preparation paths exercised. Exact amount, balance, reserve, message order and expiry checks. No appended 150 bps service fee. Unsigned by default. |
| purchase list and batch preparation | src/wallet.rs | Partial. Batch groups reviewed invoices with capacity, balance, duplicate and expiry checks. External batch signer only. No combined USDT batch, automatic splitting or downstream fulfillment. |
| USDT-TON and external USDT/USDC, get_external_invoice_status | src/purchases.rs | Partial. Injected TON balance and jetton verification required. External ETH, POL, BSC, Base and Tron allowlist, raw u128 amounts, expiry and ID checks. BSC fixture tested. Live token contracts and remaining networks unverified. |
| confirm_request, get_payment, list_payments, resolve_payment, reconcile_payment | src/client.rs, src/journal.rs | Partial. Explicit BOC reporting, file claims, manual evidence and one correlated status check. No persisted signed BOCs, automatic polling, sender index or blockchain evidence verification. |
| get_nft_withdrawal_state, get_stars_withdrawal_state, init_nft_withdrawal, confirm_nft_withdrawal, init_stars_withdrawal, confirm_stars_withdrawal, init_ads_withdrawal, confirm_ads_withdrawal, inspect_withdrawal, prepare_withdrawal, confirm_withdrawal | src/client.rs | Partial. Strict link inspection, challenge and separate confirmation. Stars fixtures cover KYC and confirmation. NFT/Ads unverified. Missing challenge fails closed. No automatic retry. |
| Python-specific exceptions, async helpers, retry policy, locks and storage | src/lib.rs, src/transport.rs, src/journal.rs | Partial. Coarse Rust errors, blocking calls, application-owned serialization. No cross-process wallet lock or general retry scheduler. |

No claim of full parity or readiness for real funds. Follow SECURITY.md for integration requirements.
