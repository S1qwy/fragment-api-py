# Rust security and integration limits

Use only your own session and wallet. The application must obtain explicit consent in official Telegram OAuth. Keep session storage private and segregated by user. Never log raw cookies, OAuth tokens, proof payloads, server response bodies, signed BOCs or withdrawal links. Use synthetic values with the mock-http feature. Disable it in normal builds.

Production Fragment requests use HTTPS, a fixed host, no automatic redirects and no ambient proxies. A rejected hash gets one refresh. Network errors on POST do not trigger replay. Raw Transport methods return protocol data. Prefer the checked client. Process rate limits and verification requirements outside the library. Stop on any ambiguous result.

Use a trusted clock, an independently authenticated sender, a verified recipient, and independently established message expectations. Never copy expected messages from the untrusted invoice. The host must verify ownership before requesting a collectible transfer. Review the TON Center provider and jetton decoder before use. Supply an external signer and durable session policy. File sessions and signed journal records are plaintext. Use an encrypted volume and a restricted directory, including explicit Windows ACLs. Never store these files in the checkout. Redis requires verified TLS and expires sessions. No local key import, real broadcasting, or automated OAuth login is supplied.

Journal claims survive reopen. Keep the directory private and dedicated to one application. Journal signing, resolution and reconciliation use an exclusive local file lock. Use a single private journal per payer. The lower-level Review::approve and Batch::approve do not persist signed BOCs or serialize different requests for the same payer. A crash or failed batch may leave claims reserved. Investigate manually and never delete claims to retry a payment. Operator evidence is not validated on-chain. A confirmed invoice requires a matching server ID. A withdrawal without a usable challenge may already have changed state. Inspect independently before further action.

Production use and live payments require separate owner review. The upstream disclosure policy below is retained for the Python reference.

---

# Security Policy

## Reporting a vulnerability

Open **Security and quality → Advisories → Report a vulnerability** to send a
private report to the maintainers. [Open the private report form](https://github.com/S1qwy/fragment-api-py/security/advisories/new).

Include as much of this information as you can.

- The affected SDK version or Git commit and where you installed it from.
- The affected operation, expected and actual behavior, and potential impact.
- Steps to reproduce the issue with a disposable wallet, plus redacted logs or
  transaction IDs relevant to the report.
- For a suspicious package, the distribution filename, its SHA-256 hash, and
  when you downloaded it.

Keep wallet mnemonics, private keys, API tokens, session cookies, and Telegram
login codes out of reports and attachments. Use redacted examples.

## Versions

If you can do so safely, check whether the issue also affects the latest
[stable GitHub release](https://github.com/S1qwy/fragment-api-py/releases/latest).
Reports about older versions and published package artifacts are welcome.
