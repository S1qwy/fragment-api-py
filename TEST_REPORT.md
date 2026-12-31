# Follow-up Rust verification

The follow-up to 4e624f7 passed 57 offline integration tests in WSL Ubuntu. The original 50 tests still pass. The seven additional tests in tests/parity.rs cover TON Center response binding, serialization and parsing of a synthetic jetton transfer cell, file session persistence, invalid Redis/OAuth setup, unresolved sender blocking across reopen, single-use BOC reporting with ID correlation, and recipient parsing with batch preflight. The synthetic signer returns a test cell without a real signature.

Run from D:\FullStack\fragment-api-rust in PowerShell.

```powershell
wsl.exe -e bash -lc 'export CARGO_TARGET_DIR=$HOME/.cache/fragment-port-target; cargo fmt --check && cargo test --offline --locked --all-features -q && cargo clippy --offline --locked --all-features --all-targets -- -D warnings && cargo check --offline --locked'
```

All four checks passed. New crates were downloaded before offline testing. No Telegram or Fragment account, live TON Center balance, Redis instance, payment, withdrawal, or blockchain broadcast was used. QR authorization, TLS Redis I/O, assignment payment and combined USDT signing still need independent integration validation. No live parity claim.

---

# Rust port verification

Tested integration commit a96b1f3 on rust/port-v1. Python source and main stayed at 6a31633c77dd3567b62bbbd1b253cce7684a90e0. Shared checkpoint 1874ecb compiled with zero tests before worker launch. Cargo 1.101.0 ran in WSL Ubuntu. Native Windows Cargo was unavailable. Initial dependency resolution used crates.io. Final checks used the locked offline cache.

From PowerShell in D:\FullStack\fragment-api-rust run the following commands.

```powershell
wsl.exe -e bash -lc 'export CARGO_TARGET_DIR=$HOME/.cache/fragment-port-target; cargo fmt --check && cargo check --locked --offline && cargo clippy --locked --offline --all-targets --all-features -- -D warnings && cargo test --locked --offline --all-features -q'
git diff --exit-code 6a31633 -- FragmentAPI pyproject.toml
git diff --check 1874ecb a96b1f3
```

All Cargo checks passed. The mock-http feature enables the loopback HTTP suite. Default builds omit its HTTP constructor.

| Test path | Passed |
|---|---:|
| tests/catalog_contract.rs | 25 |
| tests/transport_contract.rs | 13 |
| tests/payment_contract.rs | 8 |
| tests/integration.rs | 3 |
| tests/recovery.rs | 1 |
| Total | 50 |

Zero failed or ignored. No library unit or doc tests were counted. The first integrated catalog run confused auction expiry with purchase date. The corrected selector passed the original fixture. Clippy also identified an early-return simplification that was corrected. Code review covered origins, redirects, cookie scope, API error handling, immutable payment comparisons, duplicate claims and state correlation. Git whitespace checks were separate.

T3 CLI launched both Gemini Helium sessions from 1874ecb. Both completed. The lead copied their scoped worktree files and integrated them in a96b1f3. Worker branches have no independent implementation commits.

- Antigravity 1 on rust/fragment-a, [Fragment fragment-a](t3-thread://v2/7e5d2f5f-492f-42fe-84d1-6882164c11e8/mcp:121cea3e-1b6d-490a-bfb2-099ac3cef9a7)
- Antigravity 3 on rust/fragment-b, [Fragment fragment-b](t3-thread://v2/7e5d2f5f-492f-42fe-84d1-6882164c11e8/mcp:d1d01b5f-9087-4292-a428-894b92a94df8)

No live Fragment requests, credentials, OAuth sessions, real signatures, chain broadcasts, deployment or push. No Python test run, native Windows build or independent production security audit. See PORT_MATRIX.md for unverified behavior.
