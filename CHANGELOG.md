# CHANGELOG

<!-- version list -->

## v14.7.0 (2026-12-17)

- Use `iter_usernames()`, `iter_numbers()`, and `iter_gifts()` to traverse marketplace listings asynchronously with an optional item limit.
- Check external EVM and TRON invoice states with `get_external_invoice_status()`. Fragment reports whether the invoice was paid, underpaid, or expired.
- Select GRAM, USDT, or USDC for `recharge_ads()` on the networks offered by the Ads payment form. The amount is the requested recharge in GRAM. External networks return an invoice for external payment.
- Read all pages of Premium transaction history and personal bids with the existing result types.
- Publishing a version tag now runs the test matrix, publishes the distributions with PyPI Trusted Publishing, and creates the GitHub Release from these notes.

## v14.6.0 (2026-12-03)

- Load owned usernames, numbers, and gifts with Fragment's paginated `getAssetsList` API while preserving `MyAssetsResult`.
- Parse both grid and list views for gift search and validate the selected view.
- Decode HTML entities in Fragment errors and expose typed amount limits, wallet-session errors, and invoice expiry.
- Add `on_transfer_prepared`, an async review callback that receives a copy of the unsigned payment before automatic signing and broadcast.

## v14.5.0 (2026-11-23)

- Remove Gram Earnings top-up purchases, batch items, recipient lookup and obsolete result model after Fragment removed `/ads/topup`.
- Preserve past top-up history and Ads account recharge.
- Move historical migration notes to the Wiki Migrations page and update examples.

## v14.4.1 (2026-11-07)

- Define a structural client contract for mixins and wallet operations.
- Correct payment result annotations, narrow purchase batch inputs and preserve history item types.
- Handle missing journal records, optional cookies and transaction expiration consistently.
- Resolve parser type conflicts and platform-specific lock typing.
- Add mypy to development checks and CI.


## v14.4.0 (2026-11-05)

- Add external USDT invoices on BNB Smart Chain with `payment_method="usdt_bsc"`.
- Validate chain ID 56 and use 18 decimal places when Fragment omits token precision. The invoice retains the exact raw amount.

## v14.3.2 (2026-11-04)

- Add revenue withdrawal workflows from validated Fragment URLs: GET-only inspection, server initialization and separate explicit confirmation.
- Return frozen `WithdrawalInfo` / `WithdrawalRequest` models with optional metadata, KYC status and server challenge.
- Reject unsupported or ambiguous URLs, expired state, changed destinations and duplicate challenge submission in one client.
- Preserve server errors and KYC challenges; do not auto-replay uncertain confirmation requests.
- Add a review-driven example and regression coverage. No real withdrawal was executed.


## v14.3.1 (2026-11-04)

- `link_wallet()` links an already connected TON wallet using the current user session.
- `disconnect_wallet()` disconnects TON and removes `stel_ton_token` from both local cookies and the live jar.
- `logout()` ends the Fragment session, clears local cookies and deletes the persisted session.
- `mnemonic_type="ton" | "multichain"` selects validation and derivation consistently for authentication, wallet inspection, preparation and signing. Defaults: multichain/BIP-39 for `WalletTg`, TON for other contracts. Rotated Telegram Wallet phrases are validated as two BIP-39 halves.
- Ordinary wallets support 12/15/18/21/24 words where valid for the chosen scheme; `WalletTg` accepts 12 or 24. Invalid words/checksums fail locally. Requires tonutils 2.5.1+ and ton-core 0.7.1+.



## v14.3.0 (2026-11-04)

- Restore `/my/profile`, Telegram username and separately scoped `identity_verified` / `wallet_verified` fields.
- Raise `KycRequiredError` when Fragment returns `need_verify` on Stars or Ads monetization withdrawal initialization/confirmation.
- Purchases and giveaways do not preflight or require profile verification. Shared authentication and removed compatibility adapters remain absent.
- Validate profile parsing and withdrawal challenges with regression tests. Live tests of five unpaid native purchase flows succeeded on an unverified account; no payment or real withdrawal was submitted.



## v14.2.0 (2026-11-04)

- Add external USDT TRON invoices (`usdt_tron`), including network validation and exact raw token units.
- Rename external invoice models to `ExternalInvoice` and `ExternalPaymentResult`; no EVM compatibility aliases.
- Initialize external payment links before loading invoice state.
- Consolidate individual and batch purchases under `purchase`; remove duplicate purchase methods and function-style adapters.
- Remove legacy error/payment aliases and `list_sessions`; update examples and migration documentation.


## v14.1.1 (2026-11-02)

### Authentication changes

- Remove shared authentication entirely: no built-in public seed, automatic
  shared-wallet proof, shared-mode options, or method allowlist.
- Require user-owned cookies for every Fragment HTTP operation; missing cookies
  fail before network access. Offline client construction remains supported.
- Keep explicit login and cookie refresh using only the caller's wallet seed.
- Remove `wallet_auth`, `shared_auth_seed`, `nokyc_mode`, `NoKycBatchResult`,
  and the obsolete shared-auth example/module. Batches return `BatchResult`.
- Update examples, documentation, and authentication regression coverage.

## v14.1.0 (2026-11-02)

### Features and fixes

- Read account details from the full page header instead of the removed
  `/my/profile` page; leave the unavailable Telegram username empty.
- Remove KYC-specific error classification and obsolete profile verification
  fields. Keep `VerificationError` as a compatibility alias of `FragmentAPIError`.
- Match the current query-only Stars giveaway recipient search in both the
  public helper and invoice preparation.
- Parse owner and history wallet addresses from current `gram.org/address/`
  links while retaining Tonviewer support.

### Validation

- Add regression coverage for current account headers, explorer links, and all
  five native purchase/giveaway/top-up preparation flows without broadcasting.
- Check live account, price, history, marketplace, and collection-filter pages.
  The five tested invoice flows returned unsigned transactions without a KYC
  challenge; withdrawals and asset mutations were not exercised.

## v14.0.0 (2026-10-15)

### Breaking changes

- Batch purchases validate and prepare all invoices, then submit one combined
  wallet message. Oversized or invalid batches fail before sending and are never
  silently split. Downstream contract execution and fulfillment remain per invoice.
- Unsigned TON preparation requires a payer seed or complete sender account;
  the shared authentication wallet is never a payer fallback.
- Fulfillment completion must match the invoice request id. Generic page
  completion remains unconfirmed rather than being treated as delivery proof.

### Features and fixes

- Journal signed BOCs and invoice contexts before network transmission; add
  payment inspection, reconciliation, and audited operator resolution APIs.
- Coordinate payer access across local clients/processes with OS locks and
  ordinary-wallet sequence observation; expose shared-storage/lock extension points.
- Prevent automatic repayment after uncertain sends and retain recovery data
  through cancellation, network failure, and process restarts.
- Set the native service fee to 1.5% of explicit principal, rounded upward to
  integer nanotons. USDT/EVM exclusions remain unchanged; batches sum per-invoice fees.
- Support Telegram WalletTg, use contract-derived message limits, and allocate
  highload query parameters without treating sequence changes as fulfillment.
- Publish typed recovery models and concrete purchase results; split invoice,
  batch, and recovery implementation out of the client.
- Gate releases on Python 3.10–3.14 tests, static checks, and package builds.

### Documentation

- Update the project wiki with batch accounting, recovery, fees, and deployment
  requirements; keep the complete guide in the wiki rather than the source tree.

## v13.0.0 (2026-10-02)

### Bug Fixes

- **parsers**: Preserve gift attribute arrays and desktop statuses; support partial pagination
  responses; consolidate account, pricing, history, and marketplace HTML parsing
  ([`c88ffab`](https://github.com/S1qwy/fragment-api-py/commit/c88ffab58270a7a85e8b00451124b4e7d2a69b5c))

- **storage**: Atomically persist user sessions; avoid filename collisions; preserve metadata;
  propagate backend failures and close Redis resources explicitly
  ([`5df57ad`](https://github.com/S1qwy/fragment-api-py/commit/5df57ad2f0f69d627b8d9ba3555853a0f28dc654))

### Documentation

- Migrate documentation to wiki and update README
  ([`0a21d95`](https://github.com/S1qwy/fragment-api-py/commit/0a21d95ad0ae59e5f69fddd6ced92b6762797c90))

- **examples**: Provide comprehensive v13 usage examples and environment-driven execution runner
  ([`3607782`](https://github.com/S1qwy/fragment-api-py/commit/36077829c5c97df8c74c02a66a37aaf9575c133e))

### Features

- **auth**: Replace MarketApp fallback with restricted shared-wallet proof authentication; retain
  interactive Telegram authentication; reuse client-owned sessions and refresh rejected API hashes
  ([`747e3f2`](https://github.com/S1qwy/fragment-api-py/commit/747e3f21050d9c641d30d6db04ea4b6744aea381))

- **client**: Route all operations through reusable transport; restrict shared-wallet account
  access; unify purchases, giveaways, EVM invoices, exact fees, preparation, and fulfillment
  confirmation
  ([`96784e1`](https://github.com/S1qwy/fragment-api-py/commit/96784e108c2cc1d55c9e1c03fb8b20938dbc07df))

- **core**: Remove MarketApp dependency; define wallet-auth capabilities, strict validation,
  explicit native-TON fees, transaction lifecycle models, and supported wallet contracts
  ([`f9f2413`](https://github.com/S1qwy/fragment-api-py/commit/f9f2413cde3f2e4a707efcdaf1179fa9b9e28c1e))

- **wallet**: Prepare exact fee-bearing native payments; preserve binary messages; validate TON and
  USDT balances through provider state; support highload broadcasts without seqno confirmation or
  unsafe payment replay
  ([`b983c25`](https://github.com/S1qwy/fragment-api-py/commit/b983c25a0d8852ec7c19c7b93ed90565c2d8385a))

### Refactoring

- **api**: Retain public import paths and method entry points while removing duplicate transports
  and MarketApp exports
  ([`0784d5a`](https://github.com/S1qwy/fragment-api-py/commit/0784d5a1ebf52550148b386eacc0006c78b6e7bd))

### Testing

- **core**: Cover fee rounding, native-only charging, boolean rejection, original giveaway limits,
  shared-wallet access restrictions, hash refresh, session reuse, and partial gift parsing
  ([`f96370b`](https://github.com/S1qwy/fragment-api-py/commit/f96370b2a3c59812632532ea951a72ad8489354b))


## v12.1.0 (2026-08-31)

### Bug Fixes

- **client**: Add missing get_gift_filters import
  ([`e12f3e6`](https://github.com/S1qwy/fragment-api-py/commit/e12f3e621695684ade6d7817fdccef0918647955))

- **html**: Deduplicate parsed gift collections and attributes
  ([`811636c`](https://github.com/S1qwy/fragment-api-py/commit/811636c107ee6a55212470995fe419b2b75b6a03))

### Chores

- Set version to 12.0.0
  ([`22c3606`](https://github.com/S1qwy/fragment-api-py/commit/22c3606081e1722fe61dc58d1bd9fb69fdb82624))

- **release**: Bump version to 12.1.0
  ([`4c67ea0`](https://github.com/S1qwy/fragment-api-py/commit/4c67ea034e532c43ca4ab9e458a62e6d831672d3))

### Documentation

- **doc**: Add get_gift_filters method and clarify search_gifts usage
  ([`ad0062d`](https://github.com/S1qwy/fragment-api-py/commit/ad0062dc0701c7e94f05dddaa0530dddba379e66))

- **doc**: Bump version
  ([`dc624f8`](https://github.com/S1qwy/fragment-api-py/commit/dc624f805794128e59fb599fcb4031f53cc91678))

- **readme**: Update marketplace examples with gift filters and bump
  ([`d3b9aa6`](https://github.com/S1qwy/fragment-api-py/commit/d3b9aa64d27342d5670b679a24d11fe7ce892bf2))

### Features

- **client**: Expose get_gift_filters on FragmentClient
  ([`18e3b89`](https://github.com/S1qwy/fragment-api-py/commit/18e3b8902c790274564e3288edad5b6d06c05956))

- **gitignore**: Add venv/ dir
  ([`059fc14`](https://github.com/S1qwy/fragment-api-py/commit/059fc1414db4e70add48b9151ecb2c0b80d0a76d))

- **html**: Add parse_gift_filters for collections and attributes parsing
  ([`c89c0ae`](https://github.com/S1qwy/fragment-api-py/commit/c89c0ae4bc230f5fefa95662d894b54059cad954))

- **methods**: Export get_gift_filters from methods package
  ([`596ee7e`](https://github.com/S1qwy/fragment-api-py/commit/596ee7efe02eccd50ccda73b2d46a1be3b13045a))

- **purchase**: Add PaidMessageLimitError for minimum stars requirement
  ([`2a2b3ee`](https://github.com/S1qwy/fragment-api-py/commit/2a2b3ee8043c120d58760d9259906b55b98f17ec))

- **purchase**: Add PurchaseLimitError with LIMIT_EXCEEDED
  ([`f1027f4`](https://github.com/S1qwy/fragment-api-py/commit/f1027f43a20dc37cb658609c1aed70b5312eadfb))

- **search**: Add get_gift_filters method
  ([`a27510e`](https://github.com/S1qwy/fragment-api-py/commit/a27510e606fb67962432fcffda40489031160f0f))

- **types**: Add Gift Collection and Attribute filter models
  ([`85b1742`](https://github.com/S1qwy/fragment-api-py/commit/85b17421c7c48c36c953eaca1ff1a572adc816f5))

- **types**: Export new Gift filter models from results and __init__
  ([`9ca26a8`](https://github.com/S1qwy/fragment-api-py/commit/9ca26a8c4279ea65d5e75c0ad62a6712dbb95a40))

- **utils**: Export parse_gift_filters from utils package
  ([`e4e7fcc`](https://github.com/S1qwy/fragment-api-py/commit/e4e7fcc5adf3ba42ca7545580550a5d2fd72b15b))


## v12.0.0 (2026-08-25)

### Bug Fixes

- **ci**: Fix branches config for semantic-release
  ([`8598988`](https://github.com/S1qwy/fragment-api-py/commit/8598988a0a5590804e5251b89e24f82bfa4d1a0d))

- **ci**: Remove branches config, use default
  ([`6221b34`](https://github.com/S1qwy/fragment-api-py/commit/6221b34e3b7617431d3fc0660b2071af6db1ae56))

- **marketplace**: Fix missing comma in imports causing syntax error, remove usdt_gram references
  ([`8493775`](https://github.com/S1qwy/fragment-api-py/commit/8493775f34432aaec9fd139f1b6a2d88b2c8017f))

- **results**: Fix missing comma in imports, add NoKycBatchResult export
  ([`69599c2`](https://github.com/S1qwy/fragment-api-py/commit/69599c2899629fa14b994cbac5145c456f961a77))

### Chores

- **pyproject**: Drop Python 3.9 support, require Python 3.10+
  ([`b167598`](https://github.com/S1qwy/fragment-api-py/commit/b167598ad0168fef1f2f311df37d1110dc571953))

### Continuous Integration

- **release**: Add semantic-release workflow with PyPI token publishing
  ([`c0637ec`](https://github.com/S1qwy/fragment-api-py/commit/c0637ec95e309ebcd1c7ed70726a747a0d924d49))

### Documentation

- **doc**: Update documentation to v12.0.0 with No-KYC mode
  ([`240eda9`](https://github.com/S1qwy/fragment-api-py/commit/240eda93a77fa26c40ceb9406bf435624d6e1a98))

- **readme**: Update to v12.0.0 with No-KYC mode and unified usdt_ton payment method
  ([`432b109`](https://github.com/S1qwy/fragment-api-py/commit/432b109afaf1d6842adf4e991672f4c96b9106ae))

### Features

- **api**: Major version 12.0.0 with No-KYC mode
  ([`1c4112c`](https://github.com/S1qwy/fragment-api-py/commit/1c4112c2b14071f9ffe43ed910ea90cd23f79cec))

- **client**: Make cookies optional, add No-KYC mode via MarketApp API, add marketapp_token param,
  remove usdt_gram support, update operating modes
  ([`619281b`](https://github.com/S1qwy/fragment-api-py/commit/619281b3ada0731b74dc924f9f18a2573c0f1767))

- **constants**: Add No-KYC mode constants, remove usdt_gram, rename USDT master address, add
  MarketApp defaults
  ([`1ff672a`](https://github.com/S1qwy/fragment-api-py/commit/1ff672ac65179c1a912ddee250a7cb13cac4e9c6))

- **deps**: Add marketapp-api dependency and bump version to 12.0.0
  ([`2c3cf7c`](https://github.com/S1qwy/fragment-api-py/commit/2c3cf7ccc104ec5f5911ef8c348a3bc88dbea477))

- **init**: Export NoKycBatchResult and MarketAppAPIError, update version to 12.0.0
  ([`4b8035c`](https://github.com/S1qwy/fragment-api-py/commit/4b8035cf7bf6f0e22cff10214ecd8db44d191c5a))

- **models**: Add NoKycBatchResult for No-KYC batch operations, remove usdt_gram references
  ([`ab395e9`](https://github.com/S1qwy/fragment-api-py/commit/ab395e9aca348752cf5d5b7d594729b36d3626ff))

- **nokyc**: Add MarketApp API integration for No-KYC mode purchases, giveaways, price lookups and
  recipient search
  ([`ee224c3`](https://github.com/S1qwy/fragment-api-py/commit/ee224c3c0b1a2fb3335c94d3632c0ad3ded62004))

- **types**: Export NoKycBatchResult and MarketAppAPIError
  ([`4fec4a3`](https://github.com/S1qwy/fragment-api-py/commit/4fec4a3f23b9df063f2938a0a9e489471f80e5c8))

- **utils**: Export nokyc module utilities
  ([`e4d8b6b`](https://github.com/S1qwy/fragment-api-py/commit/e4d8b6bf7ca1b002b25cea19720c341c46608d4a))

### Refactoring

- **exceptions**: Remove usdt_gram references, add No-KYC mode error messages and MarketAppAPIError
  ([`5cf34fe`](https://github.com/S1qwy/fragment-api-py/commit/5cf34feec677ee8f445cc3d5fcc3f4acbfb20a6a))

- **purchase**: Remove usdt_gram payment method from normalize function
  ([`427c541`](https://github.com/S1qwy/fragment-api-py/commit/427c541cbce5192182fa46e869d3eaacf37e4acd))

- **wallet**: Renamed the variable USDT_GRAM_MASTER_ADDRESS to USDT_TON_MASTER_ADDRESS
  ([`301ac54`](https://github.com/S1qwy/fragment-api-py/commit/301ac547657a4910aa06398d628942a5b7d5c8d4))

### Breaking Changes

- **api**: Usdt_gram payment method removed, use usdt_ton BREAKING CHANGE: Python 3.9 no longer
  supported, requires 3.10+ BREAKING CHANGE: FragmentClient cookies parameter is now optional


## v11.1.0 (2026-08-25)

### Bug Fixes

- **ci**: Fix branches config for semantic-release
  ([`8598988`](https://github.com/S1qwy/fragment-api-py/commit/8598988a0a5590804e5251b89e24f82bfa4d1a0d))

- **ci**: Remove branches config, use default
  ([`6221b34`](https://github.com/S1qwy/fragment-api-py/commit/6221b34e3b7617431d3fc0660b2071af6db1ae56))

- **marketplace**: Fix missing comma in imports causing syntax error, remove usdt_gram references
  ([`8493775`](https://github.com/S1qwy/fragment-api-py/commit/8493775f34432aaec9fd139f1b6a2d88b2c8017f))

- **results**: Fix missing comma in imports, add NoKycBatchResult export
  ([`69599c2`](https://github.com/S1qwy/fragment-api-py/commit/69599c2899629fa14b994cbac5145c456f961a77))

### Chores

- **pyproject**: Drop Python 3.9 support, require Python 3.10+
  ([`b167598`](https://github.com/S1qwy/fragment-api-py/commit/b167598ad0168fef1f2f311df37d1110dc571953))

### Continuous Integration

- **release**: Add semantic-release workflow with PyPI token publishing
  ([`c0637ec`](https://github.com/S1qwy/fragment-api-py/commit/c0637ec95e309ebcd1c7ed70726a747a0d924d49))

### Documentation

- **doc**: Update documentation to v12.0.0 with No-KYC mode
  ([`240eda9`](https://github.com/S1qwy/fragment-api-py/commit/240eda93a77fa26c40ceb9406bf435624d6e1a98))

- **readme**: Update to v12.0.0 with No-KYC mode and unified usdt_ton payment method
  ([`432b109`](https://github.com/S1qwy/fragment-api-py/commit/432b109afaf1d6842adf4e991672f4c96b9106ae))

### Features

- **client**: Make cookies optional, add No-KYC mode via MarketApp API, add marketapp_token param,
  remove usdt_gram support, update operating modes
  ([`619281b`](https://github.com/S1qwy/fragment-api-py/commit/619281b3ada0731b74dc924f9f18a2573c0f1767))

- **constants**: Add No-KYC mode constants, remove usdt_gram, rename USDT master address, add
  MarketApp defaults
  ([`1ff672a`](https://github.com/S1qwy/fragment-api-py/commit/1ff672ac65179c1a912ddee250a7cb13cac4e9c6))

- **deps**: Add marketapp-api dependency and bump version to 12.0.0
  ([`2c3cf7c`](https://github.com/S1qwy/fragment-api-py/commit/2c3cf7ccc104ec5f5911ef8c348a3bc88dbea477))

- **init**: Export NoKycBatchResult and MarketAppAPIError, update version to 12.0.0
  ([`4b8035c`](https://github.com/S1qwy/fragment-api-py/commit/4b8035cf7bf6f0e22cff10214ecd8db44d191c5a))

- **models**: Add NoKycBatchResult for No-KYC batch operations, remove usdt_gram references
  ([`ab395e9`](https://github.com/S1qwy/fragment-api-py/commit/ab395e9aca348752cf5d5b7d594729b36d3626ff))

- **nokyc**: Add MarketApp API integration for No-KYC mode purchases, giveaways, price lookups and
  recipient search
  ([`ee224c3`](https://github.com/S1qwy/fragment-api-py/commit/ee224c3c0b1a2fb3335c94d3632c0ad3ded62004))

- **types**: Export NoKycBatchResult and MarketAppAPIError
  ([`4fec4a3`](https://github.com/S1qwy/fragment-api-py/commit/4fec4a3f23b9df063f2938a0a9e489471f80e5c8))

- **utils**: Export nokyc module utilities
  ([`e4d8b6b`](https://github.com/S1qwy/fragment-api-py/commit/e4d8b6bf7ca1b002b25cea19720c341c46608d4a))

### Refactoring

- **exceptions**: Remove usdt_gram references, add No-KYC mode error messages and MarketAppAPIError
  ([`5cf34fe`](https://github.com/S1qwy/fragment-api-py/commit/5cf34feec677ee8f445cc3d5fcc3f4acbfb20a6a))

- **purchase**: Remove usdt_gram payment method from normalize function
  ([`427c541`](https://github.com/S1qwy/fragment-api-py/commit/427c541cbce5192182fa46e869d3eaacf37e4acd))

- **wallet**: Renamed the variable USDT_GRAM_MASTER_ADDRESS to USDT_TON_MASTER_ADDRESS
  ([`301ac54`](https://github.com/S1qwy/fragment-api-py/commit/301ac547657a4910aa06398d628942a5b7d5c8d4))


## v11.0.0 (2026-08-20)

### Bug Fixes

- Improve marketplace history parsing and add offer history support
  ([`1526eed`](https://github.com/S1qwy/fragment-api-py/commit/1526eed8c37eff5ea98a46107040df087f2e8ab1))

### Features

- Add exponential backoff retry decorator for HTTP requests
  ([`6b8bdf4`](https://github.com/S1qwy/fragment-api-py/commit/6b8bdf4a9081f9852422e821c37825543bb31cc0))

- Add proxy, retry, session storage and new method constants
  ([`2411e05`](https://github.com/S1qwy/fragment-api-py/commit/2411e058b2f3b249cbe5d9b69d848ad68a0f4541))

- Add session storage interface with file and redis implementations
  ([`80bb67b`](https://github.com/S1qwy/fragment-api-py/commit/80bb67ba2cf6abac749d5829d85863f52f646dfd))

- Add session storage interface with file and redis implementations
  ([`cc662e5`](https://github.com/S1qwy/fragment-api-py/commit/cc662e56ef2c013d6476bf07437cb0619517a540))

### Refactoring

- Add retry decorator, proxy support and improved hash caching to HTTP utilities
  ([`628aa6c`](https://github.com/S1qwy/fragment-api-py/commit/628aa6c21586d32266b7f96c458becb06f1e4b2d))

- Bridge results.py to pydantic models for backward compatibility
  ([`7407c2d`](https://github.com/S1qwy/fragment-api-py/commit/7407c2dc9564b269100ab1dc0c6d4b554e30c900))

- Migrate HTML parsing from regex to selectolax for robustness
  ([`e55b542`](https://github.com/S1qwy/fragment-api-py/commit/e55b542721a09097b18de5bda0e505f7063cfa8a))

- Update type exports for new models and exceptions
  ([`b9ebc9f`](https://github.com/S1qwy/fragment-api-py/commit/b9ebc9f880e20e0aa55879dc3df196a0cfab9b8f))

- Use constants for item type validation in place_bid
  ([`0e4d0db`](https://github.com/S1qwy/fragment-api-py/commit/0e4d0db7f32cd926f62a25dc3c001864e788baa1))

- Use constants for item type validation in place_bid
  ([`bf1ef60`](https://github.com/S1qwy/fragment-api-py/commit/bf1ef60b6a3166a7574a50501c08518653fc2dea))


## v10.0.0 (2026-08-17)

### Bug Fixes

- Name 'item_type' is not defined
  ([`1935e70`](https://github.com/S1qwy/fragment-api-py/commit/1935e70e6e95cec84bf15ee866373885b6eb5946))

### Features

- Add unified purchase() method with GRAM naming and EVM support
  ([`5a39e2b`](https://github.com/S1qwy/fragment-api-py/commit/5a39e2b0f3c92122d82f224cbad81ac1434daadc))

- Add UNSUPPORTED_METHOD error for EVM payment methods
  ([`a91360a`](https://github.com/S1qwy/fragment-api-py/commit/a91360a2c683c66fd182ed3de7c978f2970dc1a5))

- Combine batch and single purchase into unified purchase() method
  ([`09f12db`](https://github.com/S1qwy/fragment-api-py/commit/09f12dba1ad2f96225df881cfd97d72e8a0d8d00))

### Refactoring

- Add structured logging to anonymous number methods
  ([`bb9ccc7`](https://github.com/S1qwy/fragment-api-py/commit/bb9ccc755a528d62016b05ebb7f6347f4d6ba903))

- Add structured logging to authentication flow
  ([`31038f3`](https://github.com/S1qwy/fragment-api-py/commit/31038f3c93f8f1df60a243229c3d544689627fd9))

- Add structured logging to EVM invoice parser
  ([`9aca1df`](https://github.com/S1qwy/fragment-api-py/commit/9aca1dfc9fccc6e763ce5ccdaf7bedc3a0351317))

- Add structured logging to HTTP utilities
  ([`07ec61c`](https://github.com/S1qwy/fragment-api-py/commit/07ec61c7834e311ab39874f714aac5f2ef1d279f))

- Clean up utils package exports
  ([`5b8d453`](https://github.com/S1qwy/fragment-api-py/commit/5b8d4536a40f3f78294e9d29d8c802f53b33454a))

- Improve BOC decoder with structured message support
  ([`9af9773`](https://github.com/S1qwy/fragment-api-py/commit/9af977341374f273c65ecc65e60545e7012ede8e))

- Major client overhaul with optional seed/api_key and GRAM naming
  ([`7bbf335`](https://github.com/S1qwy/fragment-api-py/commit/7bbf335e1a50c7e1c5faeebee6f76c0863458203))

- Major client overhaul with optional seed/api_key and GRAM naming
  ([`c3bbc7f`](https://github.com/S1qwy/fragment-api-py/commit/c3bbc7f478d2ec53967491521e62de0e273fc40b))

- Major wallet utilities overhaul with Toncenter and HighloadV3 support
  ([`735d6c6`](https://github.com/S1qwy/fragment-api-py/commit/735d6c6a2051d515118c70f75c7a617fc86e5d3d))

- Merge giveaway methods into single module
  ([`0511696`](https://github.com/S1qwy/fragment-api-py/commit/0511696dca1bcb46cca18f9f0cda599d39ee9446))

- Rename TON fields to GRAM with backward-compatible aliases
  ([`b7744a0`](https://github.com/S1qwy/fragment-api-py/commit/b7744a05f9a4d321e68f593da3206b6f141169d2))

- Rename TON references to GRAM in HTML parser outputs
  ([`11288db`](https://github.com/S1qwy/fragment-api-py/commit/11288db9fb74f00853bd4ae5a8b0ae2be9f83653))

- Reorganize method exports with unified purchase API
  ([`92835bf`](https://github.com/S1qwy/fragment-api-py/commit/92835bfbf060b69a34e7739120800c8243d2db14))

- Reorganize package exports and bump version to 10.0.0
  ([`0f57098`](https://github.com/S1qwy/fragment-api-py/commit/0f570987bf697711a1518cc56faad1d5ed7a4988))

- Update constants for GRAM naming and add Toncenter support
  ([`7bbf316`](https://github.com/S1qwy/fragment-api-py/commit/7bbf31624361372fe5691c37cbce4e80c72b4a81))

- Update methods __init__.py to import all purchase utilities from purchase module
  ([`a312760`](https://github.com/S1qwy/fragment-api-py/commit/a3127601f2043287c28d387c71f08332cc5f6fe1))

- Update place_bid to use GRAM naming and require wallet
  ([`228b6df`](https://github.com/S1qwy/fragment-api-py/commit/228b6df7e3f396d49998a9824a92af48df901f0a))

- Update search methods to use post_fragment_api
  ([`0ae4931`](https://github.com/S1qwy/fragment-api-py/commit/0ae49311818147311b8f23b61b93611f0fac36f1))

- Update types package exports
  ([`c0180a4`](https://github.com/S1qwy/fragment-api-py/commit/c0180a4de9289b188b9d5e9be34348d288dd3712))


## v9.0.0 (2026-08-10)


## v8.1.0 (2026-06-06)


## v8.0.0 (2026-06-04)


## v7.0.0 (2026-05-29)

### Features

- Add EVM payment methods usdt_eth usdt_pol usdc_eth usdc_base usdc_pol with EvmInvoice and
  EvmPaymentResult types; feat: add anonymous telemetry system with StatsCollector and live
  dashboard at fragment.s1qwy.ru/statistic; feat: add stats_enabled parameter to FragmentClient and
  FRAGMENT_DISABLE_STATS env var; fix: remove EVM support from topup_ton not supported by Fragment
  API; fix: clean up payment_method parameter from methods without EVM support; docs: update
  openapi.json with authentication client setup and EVM flow documentation; chore: bump version to
  v7.0.0
  ([`677e2ab`](https://github.com/S1qwy/fragment-api-py/commit/677e2ab8d34370fec7ea76b3b2ba649d4459aeb7))


## v6.1.0 (2026-05-15)


## v6.0.0 (2026-05-14)

### Bug Fixes

- Files have been fixed due to version differences
  ([`1e5323a`](https://github.com/S1qwy/fragment-api-py/commit/1e5323a8e0074964c6312739bda3421ff6382a15))

### Features

- Add comprehensive account asset management. Implemented get_my_assets, get_my_bids,
  get_assign_accounts, and assign_to_telegram.
  ([`7aeb487`](https://github.com/S1qwy/fragment-api-py/commit/7aeb4875c7d7ed5dc0b7b5acbe1646f6dc45a418))

- Add marketplace selling capabilities. Introduced start_auction and sell_asset methods for
  usernames and gifts.
  ([`7aeb487`](https://github.com/S1qwy/fragment-api-py/commit/7aeb4875c7d7ed5dc0b7b5acbe1646f6dc45a418))

- Add NFT and Stars withdrawal workflows. Included state fetching, initialization, and confirmation
  endpoints (init_nft_withdrawal, confirm_stars_withdrawal, etc.).
  ([`7aeb487`](https://github.com/S1qwy/fragment-api-py/commit/7aeb4875c7d7ed5dc0b7b5acbe1646f6dc45a418))

- Add NFT transfer functionality. Implemented search_nft_transfer_recipient, init_nft_transfer, and
  transfer_nft.
  ([`7aeb487`](https://github.com/S1qwy/fragment-api-py/commit/7aeb4875c7d7ed5dc0b7b5acbe1646f6dc45a418))

- Add Telegram Ads top-up history fetching (get_topup_history).
  ([`7aeb487`](https://github.com/S1qwy/fragment-api-py/commit/7aeb4875c7d7ed5dc0b7b5acbe1646f6dc45a418))

- Implement robust transaction confirmation logic. Added seqno and balance polling to ensure
  transactions are successfully confirmed on the TON blockchain.
  ([`7aeb487`](https://github.com/S1qwy/fragment-api-py/commit/7aeb4875c7d7ed5dc0b7b5acbe1646f6dc45a418))

- Introduce confirmReq method. Automatically sends the signed transaction BOC to Fragment,
  accelerating Premium/Stars delivery time from ~30s down to ~5s.
  ([`7aeb487`](https://github.com/S1qwy/fragment-api-py/commit/7aeb4875c7d7ed5dc0b7b5acbe1646f6dc45a418))

- Release v6.0.0 - transition to async-only, advanced tx confirmation, and extended marketplace API
  ([`7aeb487`](https://github.com/S1qwy/fragment-api-py/commit/7aeb4875c7d7ed5dc0b7b5acbe1646f6dc45a418))

### Refactoring

- Completely migrate to an async-only architecture. Removed all synchronous code (FragmentClient
  sync methods, httpx.Client usage, etc.). The old AsyncFragmentClient is now the default and only
  FragmentClient.
  ([`7aeb487`](https://github.com/S1qwy/fragment-api-py/commit/7aeb4875c7d7ed5dc0b7b5acbe1646f6dc45a418))

- Expand HTML parsers in utils/html.py to scrape data from new pages (My Assets, My Bids, Assign
  popups, Ads History).
  ([`7aeb487`](https://github.com/S1qwy/fragment-api-py/commit/7aeb4875c7d7ed5dc0b7b5acbe1646f6dc45a418))


## v5.0.0 (2026-05-11)

- Initial Release
