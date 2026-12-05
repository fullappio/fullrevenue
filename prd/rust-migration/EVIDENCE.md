# Rust migration — verified evidence

Branch `rust-migration`. Every line below was produced by a command in this repository; re-run the
commands to reproduce.

## 1. Crate tests

```
$ CARGO_TARGET_DIR=/tmp/opencode/rd-target-core cargo test -p fr-core
running 72 tests ... test result: ok. 72 passed; 0 failed
running 2 tests  ... test result: ok. 2 passed; 0 failed
running 1 doctest (ignored)

$ CARGO_TARGET_DIR=/tmp/opencode/rd-target-api cargo test -p fr-api -p fr-db
fr-api unit         6 passed
fr-api sdk_postgres 1 passed   (docker postgres:16-alpine, 46 migrations)
fr-db unit         12 passed
fr-db migrate_pg    3 passed   (116 tables, idempotent, skip detection)
fr-stores           6 passed
```

- `fr-core`: 74 tests (types, dates `toISOString`, ids, entitlements, customer-info, commission, tax,
  events/apply, storekit). `cargo clippy -p fr-core --all-targets -- -D warnings` clean.
- `fr-db`: Drizzle-compatible migrator. Applied **46 migrations** and found **116 tables** on a real
  Postgres; a second run applies 0; a journal entry Drizzle would skip is refused with its tag.
- `fr-stores`: Stripe webhook signature (HMAC-SHA256, several `v1`, 300 s tolerance, constant time).

## 2. Real RevenueCat fixtures

`crates/fr-core/tests/fixtures.rs` deserializes and re-serializes these files from
`packages/contract/fixtures/ios/`:

- `resp-customer-info-real-signed.json`
- `resp-login-real-signed.json`
- `resp-customer-info-full.json`
- `resp-customer-info-v2-schema.json`

Result: `2 passed`. This found one real gap: RevenueCat omits `ownership_type` in some responses, and
the SDK default is `PURCHASED`; the Rust type now defaults exactly the same way.

## 3. First SDK endpoint, differential against TypeScript

Both servers on the **same Postgres** (docker `postgres:16-alpine`, port 55432):

```
TS   : E2E_DATABASE_URL=postgres://…:55432/postgres PORT=5199 pnpm --filter @revenuedot/dashboard e2e:server
Rust : FULLREVENUE_DATABASE_URL=postgres://…:55432/postgres PORT=8099 fullrevenue
```

```
$ node tools/differential/run.mjs --a http://localhost:5199 --b http://localhost:8099 \
    --tag sdk --sdk-key test_7481… --sdk-user support_vip_1
[diff] PASS sdk-unauthorized (401/401)
[diff] PASS sdk-health (200/200)
[diff] PASS sdk-customer-info (200/200)
[diff] PASS sdk-invalid-key (401/401)
4 passed, 0 failed
```

Offerings and product entitlement mapping were then added, with full-document JSON equality against the
TypeScript server (22 seeded/differential cases, including secret keys, `X-Platform`, brand, gradients,
fonts, paywall components and locale fallback):

```
[diff] PASS sdk-offerings (200/200)
[diff] PASS sdk-user-offerings (200/200)
[diff] PASS sdk-pem (200/200)
[diff] PASS sdk-offerings-invalid (401/401)
8 passed, 0 failed
```

Identity (`POST /v1/subscribers/identify`, `POST /v1/subscribers/{id}/alias`) was added next: 201/200
semantics, anonymous-only aliasing, the full `mergeCustomers` transaction (subscriptions, purchases,
transactions, events, attributes, currency balances, tickets, recovery cases, win-back and experiment
dedupe), and exact 400/401/500 bodies. On a shared Postgres: **16/16 cases, 0 differences** (18 request
pairs, full-document JSON, seeded `last_seen` pinned).

A manual full-document diff of `GET /v1/subscribers/support_vip_1` (request dates and the pre-touch
`last_seen` reset to the same value) reports **0 differences** across the whole customer-info document:
entitlements, subscriptions, non-subscriptions, attributes, prices, dates, aliases and 201/200 creation.

## 3a-bis. Paywalls

`crates/fr-paywalls`: validation (17 component rules, depth, colours, actions), locale filling, the
classic/hero/minimal templates and 55 icons.

```
cargo test -p fr-paywalls            → 26 passed
13,793 real/generated paywall documents vs the TypeScript validator → 0 content differences
10 template inputs vs buildPaywall → identical JSON
55 icons → identical path/label/SVG
```

Issue arrays differ only in ordering where `serde_json` sorts map keys; no wire consumer depends on it.

## 3b. Chart engine

`crates/fr-charts` ports all ten modules of `packages/core/src/charts` (time, model, periods, catalog,
compute, run, contributors, view, rollup, attribution-report), including the 43 chart definitions.

```
cargo test -p fr-charts            → 49 passed (charts 15, period dims 8, week start 3,
                                     contributors 8, rollups 6, attribution 4, view 5)
cargo clippy -p fr-charts --all-targets -- -D warnings   → clean
cargo check  -p fr-charts --target wasm32-unknown-unknown → clean
```

The ported rollup suite seeds 160 customers and runs 24 rollup charts × 7 ranges × selector variants.

## 3c. Apple JWS verification

`crates/fr-stores/src/apple`: compact JWS parsing, 3-certificate x5c chain, P-256/P-384 ECDSA
signatures, Apple marker OIDs, validity at `signedDate`, Apple Root CA - G3 trust anchor, Xcode roots.

```
cargo test -p fr-stores            → 23 passed (9 unit + 14 integration)
cargo clippy -p fr-stores --all-targets -- -D warnings → clean
cargo check  -p fr-stores --target wasm32-unknown-unknown → clean
```

Google Play Pub/Sub payload decoding and **OIDC RS256 token verification** (audience, issuer, expiry, service-account email) are ported too; `fr-stores` is now **31 tests** (Stripe 6, Apple 14+embedded, Google 4+4), wasm32-clean thanks to the `getrandom/js` backend.

Bidirectional interop with `jose` 5.10: a Rust-signed chain verifies in jose, a jose-signed payload
verifies in Rust. The embedded root's SHA-256 fingerprint is asserted.

## 3c-bis. Test Store purchases

`POST /v1/receipts` for the Test Store (token regex, catalog type/duration/price, subscription and
one-shot writes, transactions, events, ownership transfer, idempotent re-posts, first-seen backdating).

```
[diff] 4/4 full customer-info JSON, 0 differences (monthly + consumable × purchase + repeat)
[diff] 2/2 full event payloads (INITIAL_PURCHASE, NON_RENEWING_PURCHASE) byte-identical
DB rows identical: 2 subscriptions, 2 non_subscriptions, 4 transactions, 4 events
```

With the same Postgres, TypeScript on 5299 and Rust on 8199. Not ported: webhook/integration
deliveries, FX conversion, refunds, the background expiration tick.

## 3d. Overview metrics (v2)

`/v2/projects/{id}/metrics/overview` and `/metrics/history` are ported with session-cookie and `sk_`
auth, the role/scope checks, the six cards, deltas and daily history.

```
node tools/differential/metrics.mjs --a http://localhost:5199 --b http://localhost:8099
57 passed, 0 failed   (6 metrics × 7/28/90/365 × production/sandbox + auth and parameter failures)
```

Run by me against the live TypeScript and Rust servers on the same Postgres. The differential caught a
real nondeterminism (HashMap vs insertion-order sum) and a duration fallback bug; both fixed.

## 3e. One Rust Worker serves the API and the Leptos dashboard

`fr-api-worker` now answers API paths itself and falls back to the `ASSETS` binding (the Leptos
`dist`) for everything else, with `not_found_handling = "single-page-application"`.

```
worker-build --release        → build/worker/shim.mjs
wrangler dev --port 8799      (workerd, local)
GET /v1/health                200 {"status":"ok"}
GET /login                    200, the Leptos index.html
visual parity /login          React :5199 vs Worker :8799 → 0.0000 %
```

This is the full-Rust Cloudflare shape: one Worker, wasm API, wasm/JS UI, SPA fallback. The
TypeScript Worker remains the production one until the cutover.

## 3f. Dashboard auth and v2 catalog

- Auth: `GET /auth/config`, `POST /auth/login`, `logout[/all]`, `GET /auth/me`, PBKDF2 hashes
  compatible with the TypeScript rows, identical cookie attributes. **28/28 differential**, cookies
  cross-accepted by both servers, `/auth/me` full-document equality.
- Catalog v2: 8 read routes (apps, products, entitlements, offerings, list/detail), exact RevenueCat
  shapes, pagination and expands. **91/91 differential, 0 ignored fields** against TypeScript on the
  same Postgres (`tools/differential/catalog.mjs`).
- Trusted Entitlements signing: 180-byte `X-Signature` (intermediate key, expiration, root signature,
  salt, payload signature), `.well-known` key route, **17 unit tests**. Verified outside our code:
  node:crypto rebuilt the message and verified a Rust signature (length 180, root and payload
  signatures, expiration days), and RevenueCat's published `SigningTests.swift` vectors verify
  through the same layout. WebCrypto KAT for seed `00..1f` matches the Rust root public key.

## 3g. Zola marketing site (home)

`apps/site-rust` is a Zola 0.23.6 site rendering the home page from the Astro baseline; CSS, fonts,
images and inline JSON-LD are byte-identical. The Astro `dist` is served on :5201 and Zola on :5202.

```
[parity] PASS site-home 1440x1000 diff=0.0000%  (full page 22,160,160 px also 0)
[parity] PASS site-home  390x844  diff=0.0000%  (full page 8,399,430 px also 0)
[parity] PASS site-pricing 1440x1000 / 390x844 diff=0.0000%  (full page 13.5 M / 5.1 M px)
[parity] PASS site-compare 1440x1000 / 390x844 diff=0.0000%  (full page 5.1 M / 2.4 M px)
[parity] PASS 19 site-feature-* pages 1440x1000 diff=0.0000% (and 3 at 390, full page paywalls)
[parity] PASS 38 site-integration-* pages 1440x1000 diff=0.0000% (and 3 at 390, full page data-exports)
[parity] PASS 10 site-compare-* pages 1440x1000 diff=0.0000% (2 at 390, full page fullrevenue-vs-revenuecat)
[parity] PASS 8 alternative/self-host pages 1440x1000 diff=0.0000% (2 at 390, full page)
[parity] PASS 22 sdks/stores/solutions detail pages 1440x1000 diff=0.0000% (6 at 390, full page ios)
[parity] PASS 5 hub/vendor-pricing pages 1440x1000 diff=0.0000% (2 at 390, full page superwall)
[parity] PASS 16 standalone/legal/tool pages 1440x1000 diff=0.0000% (2 at 390, full page contact-sales)
[parity] PASS 43 chart pages + 45 glossary pages 1440x1000 diff=0.0000% (6 at 390, full page chart/mrr)
[parity] PASS 3 hubs + 42 error pages + 6 watch pages 1440x1000 diff=0.0000% (5 at 390, full page charts hub)
[parity] PASS docs/blog/changelog hubs + 8 docs pages 1440x1000 diff=0.0000% (2 at 390, full page quickstart)
[parity] PASS 203 remaining docs pages 1440x1000 diff=0.0000% (24 at 390, full page going-to-production)
[parity] PASS 63 blog posts + 10 docs indexes 1440x1000 diff=0.0000% (3 at 390, full page)

**The Zola site now covers all 552 Astro content routes at 0.0000 %.** Build outputs match too:

- sitemap: 552 URLs on both (Astro `lastmod`/video entries omitted by Zola)
- robots.txt, `_headers`, `llms.txt` (172,795 B) and `llms-full.txt` (3,792,573 B) byte-identical
- 404 page **0.0000 %**
- `_redirects`: Astro's 30 rules + 551 generated `.html → /…/` 301 rules

The Zola output also runs on **Cloudflare Workers static assets** (`apps/site-rust/wrangler.toml`,
`wrangler dev`): `/`, `/pricing/`, `/docs/guides/going-to-production/` and a blog post answer 200, and
`site-home` + that docs page are **0.0000 %** against the Astro baseline on workerd.

Search: `scripts/rust/build-site.sh` runs **Pagefind 1.5.2** (a Rust indexer) on the Zola output;
285 pages are indexed, 3.5 MB, and the docs templates import `/pagefind/pagefind.js` exactly like Astro.
[parity] PASS paywall editor 1440x1000 / 390x844 diff=0.0000% (temporary trial_timeline fixture)
[parity] PASS apps / api-keys / app-detail 1440x1000 (and 390 for lists) diff=0.0000%
[parity] PASS web 0.0168 % (origin port only), web-discounts and funnels 0.0000 % at 1440/390
[parity] PASS 6 lifecycle pages 1440x1000 / 390x844 diff=0.0000 % (support 0.0336 % noise)
[parity] PASS targeting and experiments 1440x1000 / 390x844 diff=0.0000 %
[parity] PASS ads / ads-rewards / ads-admob 1440x1000 / 390x844 (0.0171 % callback-port only)
[parity] PASS 5 account pages 1440x1000 / 390x844 diff=0.0000 %
[parity] PASS billing / new-project / receive-project 1440x1000 / 390x844 diff=0.0000 %
[parity] PASS experiment edit/detail and funnel builder 1440x1000 / 390x844 diff=0.0000 % (temporary fixtures)
[parity] PASS AI assistant 1440x1000 / 390x844 diff=0.0000 % (settled state; scripted turn smoke)
[parity] PASS auth / integrations / partner (Slack) / zendesk 1440x1000 / 390x844 diff=0.0000 %
[parity] PASS exports / attribution / benchmarks 1440x1000 / 390x844 diff=0.0000 %
[parity] PASS catalog detail/editors and virtual currencies 1440x1000 (2 at 390) diff=0.0000 %
[parity] PASS webhook new/edit forms 1440x1000 / 390x844 diff=0.0000 %
[parity] PASS site-features / site-integrations / site-migrate / site-open-source
               1440x1000 / 390x844 diff=0.0000% (full page also 0)
```

The other 55 pages (docs, blog, pricing, comparisons, programmatic SEO) remain Astro until their
blocks land.

## 3g-bis. Trusted Entitlements end to end

Release binary started with a fresh `FULLREVENUE_SIGNING_KEY`; `GET /v1/health` with `x-nonce` and a
Bearer key returned `X-Signature`. An independent Node script parsed the 180 bytes and verified:

```
signatureBytes: 180
headerBytes: 100
expirationDays: 20817
rootSignature: true
payloadSignature: true
```

The message was rebuilt from the SDK layout (`salt ‖ apiKey ‖ nonce ‖ path ‖ post-hash ‖ headers-hash
‖ request time ‖ etag ‖ body`) and the root public key was derived from the seed with `node:crypto`.

## 3h. Self-host release binary

```
cargo build --release -p fr-api-node    → 46.85 s
target/release/fullrevenue          → 2.8 MB
GET /v1/health                          → {"status":"ok"}
GET /auth/config                        → {"edition":"self-hosted","signup":"closed",…}
POST /auth/login (e2e user)             → 200, cookie
GET /auth/me                            → e2e@fullrevenue.test, 1 project
GET /v2/projects/{id}/products?limit=3  → 200
GET /v2/projects/{id}/offerings         → 200, current offering
```

The **Docker image** built from `deploy/docker/Dockerfile.rust` is **42.3 MB** (distroless, non-root);
started against `fr_parity2`: `/v1/health` 200, `/auth/config` self-hosted, `/auth/login` 200.

Run against the same Postgres (`fr_parity2`). The **release binary** also passes the live differentials:
`catalog.mjs` **48/48** and `metrics.mjs` **57/57** against TypeScript on the same database.
`GET /.well-known/fullrevenue-signing-key` returns a public key byte-identical to the one derived from
the seed with `node:crypto`. `deploy/docker/Dockerfile.rust` packages this binary
(distroless, non-root). The Worker and this binary mount the same axum router.

## 3i. Enterprise licences

`crates/fr-ee` starts the `ee/` port with `ee/server/license.ts`: `frl1_` payload + Ed25519 signature,
feature list (`*` or named), edition matching, development mode (self-hosted only), 14-day grace and
the exact expiry messages. 7 tests, clippy and wasm32 clean.

## 3j. v2 customers read API

Customers list/search/keyset, detail (alias-resolved), summaries, subscriptions, purchases, events,
virtual currency balances, attribution, the five built-in customer lists and CSV export.

```
cargo test -p fr-api -p fr-db        → 88 unit + 9 Postgres integration suites
customers_differential.mjs          → 92/92 identical requests, 89 strict (counted_at volatile)
```

Only `current_offering.source/experiment` members differ (targeting/experiment resolution is the next
block). Saved audiences and the filter builder return the TS 404/400 shapes for now.

## 3k. Worker live on workerd with Hyperdrive

`wrangler dev` (local workerd) with the local Hyperdrive connection string, Rust Worker, real
Postgres (`fr_parity2`):

```
GET /auth/config                     → {"edition":"cloud","signup":"open",…}
POST /auth/login (e2e user)          → 200, session cookie
GET /v2/projects/{id}/products       → 200
GET /v2/projects/{id}/customers      → 200
GET /v2/projects/{id}/metrics/overview → 200 {"currency":"USD","metrics":[…]}
GET /v1/health                       → 200
```

This is S1's 200 path: Workers → Hyperdrive → `worker::Socket` → `tokio-postgres` → Postgres.
The session cookie minted by the Worker is accepted by the TypeScript server and `/auth/me` is identical
(minus the account block), and the **Worker itself** passes the live differentials: `catalog.mjs`
**48/48** and `metrics.mjs` **57/57** against TypeScript on the same database.

**Asset size:** the unstripped Leptos release wasm was 31.4 MB raw, above the 25 MiB per-asset limit.
`strip = "symbols"` in the dashboard release profile plus binaryen 133 `wasm-opt -Oz --strip-debug
--strip-producers` in `scripts/rust/build-dashboard.sh` take it to **2,696,970 bytes (2.7 MB)**, 970 KB
gzip. CI installs binaryen. The full Worker with `ASSETS` now starts, serves `/` and `/login`, and
`GET /login` is **0.0000 %** identical to React at 1440×1000 and 390×844 on workerd.

## 3l. v2 webhooks and project settings

- Webhooks read surface: states, integration list/detail, delivery log and one delivery (masked
  Authorization, exact cURL/body, attempt log). **77/77 differential, 0 ignored fields**, including
  pagination, filters and 400/401/403/404. The port preserves jsonb text order (`payload::text`
  compaction) because `serde_json` would reorder the webhook body.
- Project settings: General, Brand, Blocked customers, tab rail; save/brand/block actions exercised.
  **0.0000 %** at 1440 and 390 for the three tabs.

## 3m. Paywalls, transactions and setup health

Paywall list/detail (published/draft components, offering, AI availability), the transaction feed
(keyset ties, sandbox/production, customer alias, price rules) and the full setup-health document.

```
cargo test -p fr-api -p fr-db      → 106 unit + 11 Postgres suites
paywalls_differential.mjs          → 62/62 identical (59 strict; 3 differ only in checked_at)
dashboard e2e differential         → 7/7 full documents
```

The paywall AI answer is byte-identical without a key; the e2e fake model and Workers AI binding are
later blocks.

## 3n. API keys and apps

List/create/revoke API keys (plaintext once, scopes, escalation and Cloud-email gates, `last_used_at`),
public API keys, app create/delete, Test Store/App Store/Play field validation.

```
cargo test -p fr-api -p fr-db      → 116 unit + 11 Postgres suites, 152 new assertions
api_keys_differential.mjs          → 108 cases: 94 strict reads, 14 normalized writes, 0 failed
```

A key/app created by one server is read identically by the other. App update + secret sealing are later
blocks (create refuses secrets rather than storing them in clear).

## 3o. Audiences and saved lists

Audience CRUD, filter options, previews, `customer_lists?list=` / `rules=`, CSV, and the full condition
evaluator (23 operators, OR groups, version/date/duration comparisons, attribution/entitlement access).

```
cargo test -p fr-api -p fr-db   → 118 unit + 12 Postgres suites (127 new assertions)
audiences_differential.mjs      → 129/129 requests identical, 129/129 strict
```

Targeting-rule/experiment/win-back CRUD and the background counting job remain later blocks.

## 3p. Webhook writes, test and retry

Create (secret once), partial update/pause, delete, send test event, retry a delivery, plus the TS `.set({})`
500 quirk.

```
cargo test -p fr-api -p fr-db      → 125 unit + 13 Postgres suites (187 new assertions)
webhooks_write_differential.mjs    → 86/86 identical (70 strict, 12 normalized, 4 stored rows)
webhooks_differential.mjs          → 77/77 strict (read surface unchanged)
```

Outbound delivery (`deliverDue`/`attempt`) and the queue worker are the remaining piece; retried
deliveries are requeued but stay pending until that block.

## 3q. Google Play mapping and sync

`fr-stores/src/google/`: Play payloads → verified purchases (states, trial/intro/prepaid phases, prices,
country, sandbox, acknowledgement, voided/refund), every androidpublisher URL/body shape behind a
`PlayTransport` trait, and the sync decisions (renewal adoption, grace/hold/pause, refunds, one-time).

```
cargo test -p fr-stores      → 90 lib tests (77 Google) + 14 Apple integration
cargo clippy / wasm32        → clean
```

5 event tests run through `fr-core::diff_subscription`, asserting INITIAL_PURCHASE/RENEWAL/BILLING_ISSUE/
PAUSED/CANCELLATION/UNCANCELLATION/refund/NON_RENEWING_PURCHASE. HTTP adapter, service-account OAuth and
the Pub/Sub route/DB glue remain.

## 3r. Paywall writes

Create/update (revision guard)/delete, attach/detach offering, publish/unpublish, duplicate, versions
(save/list/read/restore), template get/put, and AI generation preflight + rate limits (the model call
returns the TS 502 without a provider).

```
cargo test -p fr-api -p fr-db   → 135 unit + 15 Postgres suites (193 new assertions)
differential                   → 208/208 identical (150 strict, 11 normalized, 44 status, 3 stored rows)
```

Gallery templates and `/paywalls/validate` remain; audit/go-live middleware unchanged.

## 3s. Apple store mapping, notifications and Server API

`fr-stores/src/apple/`: StoreKit 2 transaction/renewal mapping (periods, offers, plans, 248 storefronts,
prices, refunds, consent, win-back), ASN v2 decoding/verification and the apply/state decisions, and the
full App Store Server API surface (history/refunds/statuses/consumption/retention/extensions), with a
real ES256 `.p8` signer, retry/`Retry-After`, typed errors and redacted credentials.

```
cargo test -p fr-stores   → 153 lib + 63 integration tests
fmt / clippy / wasm32 / rustdoc → clean
```

Remaining: HTTP adapters (`worker::Fetch`, reqwest), DB glue (`store_notifications`, apply from store,
receipt lookup) and the notification route.

## 3t. Cloudflare Email Sending from Rust

`crates/fr-email-spike` (standalone Worker entry, no axum): structured `SendEmailBuilder` and raw MIME
paths. Local wrangler (workerd) proof:

```
GET /send      → 200 {"ok":true,"message_id":"<…@example.com>","attachment":"proof.txt",…}
GET /send-raw  → 200 {"ok":true,"bytes":1303,…}; wrangler wrote the .eml with nested multipart
missing binding → 503 {"error":"missing_binding","binding":"EMAIL",…}
unverified sender → 503 {"error":"send_failed","message":"email from … not allowed",…}
wasm: 160,797 bytes raw / 62,619 gzip
```

DKIM/real inbox delivery is not proven (no account/domain); local simulation is the limit of this spike.

## 3u. Assistant Durable Object in Rust (S2)

`crates/fr-assistant` + `fr-api-worker`: `#[durable_object(websocket)]`, SQLite storage, WebSocket
upgrade/broadcast, history persistence.

```
cargo test -p fr-assistant  → 17 passed
wrangler dev (8794):
  POST /agents/assistant/demo/messages → 201 row
  GET  …/messages                      → history
  WS frames: ready/message/delta/message/done; HTTP POST broadcast to an open socket
  restart with the same --persist-to → all rows and full history in the next `ready`
worker wasm 3,848,672 raw / 1,376,834 gzip (+115 KB gzip from the baseline)
```

It is the transport/state skeleton only: no model call, auth/ownership, tools/approvals, caps or
resumable stream cursor yet.

## 3v. Enterprise OIDC and domain verification

`fr-ee/src/sso/`: outbound URL guard, OIDC discovery/cache, PKCE, state/nonce, token exchange
(Basic/post), JWKS cache + refresh on unknown kid, ID-token verification (RS/PS/ES/EdDSA, iss/aud/azp/
nonce/exp/nbf/iat, email/group claims), the callback decision order, plus TXT/CNAME verification over
DoH for SSO and custom domains.

```
cargo test -p fr-ee   → 64 tests (36 unit + 19 OIDC + 9 domains), no network
fmt / clippy / wasm32 → clean
```

HTTP routes/DB glue, SCIM and SAML (documented TS exception) remain.

## 3w. Targeting rules

Rules CRUD/reorder + SDK application: override → first live rule whose audience matches → placements
overlay → `targeting:{revision,rule_id}`; the full context builder (eight headers, stored fallbacks,
alpha-3 storefront normalisation).

```
cargo test -p fr-api -p fr-db   → 136 unit + 16 Postgres suites (138 new assertions)
targeting_differential.mjs      → 82/82 identical, 82/82 strict
```

Experiments' variant overlay remains the only documented gap (the differential shows the exact
divergence for enrolled customers).

## 3x. Stripe store

Stripe subscription/Checkout mapping (periods, trials, past_due/unpaid, proration, tax, mode), event
routing/dedupe, Connect account events, refund plans and the full API/form-encoding surface behind a
transport trait.

```
cargo test -p fr-stores   → 292 tests (153 unit + 63 Apple + 76 Stripe)
fmt / clippy / wasm32     → clean
```

HTTP adapter, Connect OAuth state/sealing, DB glue and the notification routes remain.

## 3y. SCIM 2.0

`fr-ee/src/scim/`: RFC 7644 filter parser/evaluator (all operators, value paths, caseExact, depth/length
limits), PATCH add/replace/remove (Okta/Entra forms, filters, multi-valued), User/Group resources,
discovery, projection, pagination/ETags and deprovisioning plans.

```
cargo test -p fr-ee   → 96 tests (36 lib + 19 OIDC + 32 SCIM + 9 domains)
random differential   → 500 filters × 40 resources + 600 PATCH bodies, 0 differences
```

DB/HTTP routes, membership persistence and account side effects remain. SAML stays the TS exception.

## 3z. App Store Server Notifications route

`POST /v1/notifications/apple/{app_id}`: JWS verification (Apple root or Xcode cert), bundle/app checks,
`store_notifications` recording with UUID dedupe (processed replay = 200 no-op; failed retry
reprocessed), rejected-request bucket 30/IP/10 min → 429, apply through the receipt pipeline, app
`last_notification_at`.

```
cargo test -p fr-api -p fr-db   → 140 unit + 17 Postgres suites (123 new assertions)
TS reference suite              → 29/29 passed
```

Secrets unsealing, consumption payloads, refund-control rows and forwarding remain.

## 3aa. Import/export archive core

`crates/fr-importer`: gzip/JSONL/checksums/tar, AES-256-GCM+PBKDF2 sealed boxes (Node-WebCrypto
interop), the 71-table FK order/metadata, manifest verification, archive build/read, dry-run planning,
RevenueCat conversion/catalog planning, reports, move state.

```
cargo test -p fr-importer   → 58 unit + 11 integration
fmt / clippy / wasm32       → clean
```

DB adapter, HTTP apply, CLI, streaming/R2 remain.

## 3ab. Stripe notification routes and CLI

- `POST /v1/notifications/stripe/{app}` (signature, dedupe, subscriptions/checkout/refunds, hosted
  checkout completion) and `POST /v1/notifications/stripe-connect` (account.updated/deauthorized),
  with the same rejected-request buckets and 7101 retry answer. 140 unit + 17 integration suites green.
- `crates/fr-cli`: `import` (verify/dry-run/state/resume/ids/passphrase, JSON report), and the
  export/move/admin/RevenueCat commands with exact flags but a clear not-ported exit. 28 tests,
  release binary 1.21 MiB.

## 3ac. Rust MCP server

`crates/fr-mcp` (rmcp 3.12, stdio): six read-only tools (`get-metrics`, `list-customers`,
`get-customer`, `list-offerings`, `list-products`, `get-setup-health`) with explicit schemas, project
resolution, a `FullRevenueApi` trait (reqwest or fake), redacted key, clean stdout.

```
cargo test -p fr-mcp       → 53 tests, schema snapshots, no network
cargo build --release      → 5.96 MiB binary
```

OAuth 2.1, write tools/approvals, HTTP transport and the remaining ~28 tools are later blocks.

## 3ad. Google Play notification route

`POST /v1/notifications/google/{app}`: Pub/Sub envelope, optional OIDC (audience/service account,
JWKS refresh), base64/package checks, `gpn_` dedupe, TEST/subscription/one-time/voided/pause dispatch,
Play reads behind `PlayGateway`, apply through receipts, acknowledgement, rejected buckets and the
same 200/400/401/500/503 semantics.

```
cargo test -p fr-api -p fr-db   → all green (new google_notifications_postgres suite)
fmt / clippy / wasm32           → clean
```

OAuth token source, real HTTP transport, secret unsealing, forwarding and the delivery worker remain.

## 3ae. Outbound webhook delivery

`deliver_due`/`run_delivery_tick`: due selection, 2-minute lease, one in-flight per webhook, signature
per attempt, 5/10/20/40/80-minute backoff then failed, attempt log with scrubbing and 30-day pruning,
disabled/moving skips.

```
cargo test -p fr-api -p fr-db   → 145 unit + 20 Postgres suites (12-section delivery suite)
lease/race proof: 2 concurrent runs → 1 request, attempts=1; 12 webhooks, concurrency 3 → max 3 in flight
```

`kick`/scheduler wiring and the integrations queue remain; the transport is a trait seam.

## 3af. Final gate

`scripts/rust/check.sh` (fmt, clippy, workspace tests, wasm checks, worker wasm, dashboard
build+wasm-opt) exits 0: **905 tests across 68 test binaries**, dashboard wasm 5.68 MB raw /
2.09 MB gzip.

Final Worker (workerd) against TypeScript on the same Postgres:
`/login` 1440 + 390 **0.0000 %**, `catalog.mjs` **48/48**, `metrics.mjs` **57/57**.

## 3ag. Store HTTP adapters and OAuth

`fr-stores/src/http/`: `reqwest` (native) and `worker::Fetch` (wasm) adapters for Apple/Play/Stripe/token
calls (15 s timeout, no redirects, 4 MiB cap, Retry-After), Google service-account RS256 assertion +
cached token exchange (one-minute margin, bounded cache), Apple ES256 token cache hooked into
`AppStoreServerApi`.

```
cargo test -p fr-stores   → 325 passed (13 native HTTP, 13 OAuth, 4 Apple cache, 3 cache units, …)
clippy / wasm32 / native  → clean
```

SSRF guard, sealed credentials and the fr-api deployment wrappers remain.

## 3ah. Assistant turn/model loop

`fr-assistant`: provider selection (Gateway/OpenAI/Anthropic/Workers AI), SSE byte decoder, three stream
dialects, ≤8 tool steps, approval gate, stop/errors, 60-turn history, caps with rollback and the exact
AI SDK 7 UI message stream (`text-*`, tool cards, approvals, finish/abort/error, `[DONE]`).

```
cargo test -p fr-assistant   → 124 passed (no network/model)
fmt / clippy / wasm32 / doc  → clean
worker-build                 → whole Worker 2.32 MB gzip
```

DO route wiring, real 31 tools, HMAC approvals, usage persistence and audit remain.

## 3ai. Web billing v2

16 routes: web overview/provider, web config, web products, purchase links, funnels (+AI/generate
preflight), discounts/codes (CRUD/enable/disable), web_domain read. Exact shapes, slugs/domains,
counts/status/problems and error bodies.

```
cargo test -p fr-api -p fr-db   → 162 unit + 25 Postgres binaries (full-document goldens)
web_billing_differential.mjs    → 93/93 (72 strict, 21 normalized writes)
```

Stripe network writes, sealed secrets, Connect OAuth, DNS verification, funnel publish/analytics,
checkout/hosted pages and the actual model call remain.

## 3aj. Assistant DO wired

`/agents/assistant/{id}`: `POST /chat`, `/approve` (once-only claim), `/usage`, `/approvals`, messages,
WebSocket frames; SQLite tables for messages/transcript/owner/usage/minute/approvals; providers and
the fake demo transport/executor.

```
cargo test -p fr-assistant   → 162 passed
worker-build                 → 2.45 MB gzip
workerd smoke: chat → approval card → approve → tool output → finish; replay 409; usage; WS two-step
```

The Worker route still trusts `x-fullrevenue-ai-*` (auth/ownership), approvals lack HMAC, and the 31 real
tools/audit remain.

## 3ak. Secret sealing

`crates/fr-secrets`: exact `v1:<key id>:<nonce>:<ciphertext+tag>` / `plain:` format, AES-256-GCM, key ring
from `FULLREVENUE_ENCRYPTION_KEY` with HKDF signing-key fallback, rotation/merge/hints.

```
cargo test -p fr-secrets   → 36 tests (29 + 7 cross-language vectors)
Node WebCrypto vectors: TS seal → Rust open; Rust fixed-nonce seal → byte-identical; real TS unseal opens Rust
```

DB/store/route wiring and key sourcing adapters remain (landed in §3ao).

## 3al. Enterprise organizations and custom roles

Org CRUD/members/projects/seats, 33 scopes, custom roles, plan gates, enterprise `projectAccess`, audit
writes, `/v2/enterprise`.

```
cargo test -p fr-api -p fr-db -p fr-ee   → 342 tests across 31 binaries (279 assertions suite)
differential vs ee/e2e (EE_DEV)          → 232/232 identical + 8 state-change steps
cloud plan gating                         → none/pro/enterprise identical
```

SSO/SCIM routes, role mappings, audit reads, retention tick and the Worker EeConfig wiring remain.

## 3am. Assistant route auth

The Worker `/agents/assistant/{id}` now enforces: id shape, Origin host, `Sec-Fetch-Site`, session
cookie (no `sk_`, matching TS), conversation ownership/membership/runtime, enterprise project access and
SSO policy; it strips every client `x-fullrevenue-ai-*` and sets owner headers from the DB. 401/403/404
bodies match TS; 18 worker tests + workerd smoke (two users, forged headers, WS 101/401).

## 3an. Imports, exports and moves API

Import tokens (hashed, 24 h), dry-run/begin with archive interop, sliced export jobs with manifest/checksums,
per-file and signed download, delete/expiry, move start/pause/forward/cancel/finish/state.

```
cargo test -p fr-api -p fr-db   → 233 tests (194-assertion imports/exports suite)
differential                    → 51/51 (39 strict, 10 normalized), byte-identical tars
```

Import file application (`PUT /files`, verify/finish), the move execution loop, R2 storage, the tick and
verify-purpose exports remain.

## 3ao. Store secrets, gateways and runtime state

The sealed store credentials are now opened where the store clients need them, and both runtimes
inject real transports:

- `fr-api::store_secrets` ports `withStoreSecrets`, `withStoreSecretsOrNone`, `sealStoreSecrets`
  and `takeStoreSecrets` over `fr-secrets`: `apps.secrets` opened in memory, Stripe Connect's
  platform key/account injection, the key-id cleanup when a value cannot be opened, and the 422
  `store_error` refusal that never drops a field it cannot open.
- `fr-db` rows carry the sealed column (`NotificationAppRow.secrets`, `AppCatalogRow.secrets`) and
  `apps::insert` writes the sealed text and its hints. App creation seals a body's store secrets
  instead of refusing them.
- `fr-api-worker/src/gateways.rs`: `StripeHttp`, `PlayHttp`, `GoogleServiceAccount<TokenHttp>`,
  `AppleHttp` over `worker::Fetch`, Google's OIDC certificate set, and the webhook delivery
  transport. `state_for` builds `AppState::from_vars` (edition, sign-up, paywall model, Stripe
  Connect, enterprise licence/Cloud/`FULLREVENUE_EE_DEV`, signing/encryption keys) once per isolate
  and injects the gateways.
- `fr-api-node/src/gateways.rs`: the same five seams over `reqwest`, the same state builder, and a
  Tokio interval that runs the delivery tick every minute (and prunes attempt logs hourly).
- Worker `#[event(scheduled)]`: `run_delivery_tick` + hourly `run_delivery_prune_tick`, behind the
  `* * * * *` cron in `wrangler.toml`.

```
cargo test -p fr-api -p fr-db -p fr-api-worker -p fr-api-node  → 269 passed across 27 binaries
clippy -D warnings (4 crates, all targets)                     → clean
cargo check --target wasm32-unknown-unknown                    → clean
worker-build --release                                         → 2.83 MiB gzip (47 % of 6 MB), 8.0 MiB raw
Node/WebCrypto fixtures                                        → crates/fr-api/tests/vectors/app_secrets_ts.json
```

Proofs: a TS-sealed map (Apple `.p8`, Play service account, Stripe keys, Paddle/Roku/Galaxy) opens
in `store_secrets`; the Play and Stripe notification Postgres suites now seed the service
account/key only in `apps.secrets`, so every re-read and signature proves the unsealing; the Stripe
suite also keeps a key-B sealed app answering 500 and a Connect target whose platform key is
injected. Workerd smoke: `/healthz`, `/v1/health` and `/` answer, and
`GET /__scheduled?cron=*+*+*+*+*` runs the handler (a `hyperdrive_connect` span, then the expected
connection-refused warning with no database listening).

Remaining: R2/S3 archive storage, real store credentials in CI, the Stripe Connect OAuth flow, EE
SSO/SCIM routes, and `deps.kick` after a write (deliveries wait for the next tick). App update
(`POST …/apps/{id}`) is still unported; `sealStoreSecrets`'s refusal rule is implemented and tested
for it.

## 3ap. Experiments API

12 routes: list/create/update/delete, reorder, estimate, start/pause/stop (start resumes), results +
CSV, the full stats/results port, and the SDK overlay (held enrollment, bucket admission, variant
offering/placements, EXPERIMENT_ENROLLMENT event).

```
cargo test -p fr-api -p fr-db   → 237 unit + 25 Postgres suites (208 assertions)
experiments_differential.mjs    → 154/154 identical (27 reads, 95 errors, 12 SDK docs, 5 CSVs, 15 writes)
targeting_differential          → 84/84 strict (the experiment cases now match)
```

AI draft and the >25k-enrollment approximation branch remain.

## 3aq. Analytics, import apply and moves

- Ads/attribution/benchmarks: overview/breakdowns/AdMob read+disconnect, reward rules/ledger, Apple report,
  attribution report, benchmark deciles/settings. `83/83` differential; 291 fr-api/fr-db + 10 fr-charts tests.
- Import apply: file uploads, members, verify (purpose-verify export), finish (webhook secrets/credentials/
  domains/live), 72-file/71-table archive apply, idempotence. `imports_apply_differential` 11/11.
- Move execution: export→plan→begin→copy→verify→pause→finish→forward, the `x-fullrevenue-moved-to` gate
  (forward/pause/503/423/508), fake two-server test end to end.

R2/S3 storage, real move HTTP adapter, move tick/cache, AdMob OAuth/SSV, Apple sync, benchmark nightly
job and checkout/pay pages remain.

## 3ar. Enterprise single sign-on and SCIM routes

`fr-api/src/sso.rs` (15 method+path routes) and `fr-api/src/scim.rs` (22), on `fr-db/src/ee_sso.rs` and
`ee_scim.rs`, with SAML connection settings in `fr-ee/src/sso/saml_config.rs`. The adapters inject the
outbound transport (`fr_api::SsoTransport`): `reqwest` for self-host, `worker::Fetch` for the Worker.

- SSO admin: `GET|POST …/sso/connections`, `GET|POST|DELETE …/sso/connections/{id}`,
  `GET|POST …/sso/domains`, `POST …/sso/domains/{d}/actions/verify`, `DELETE …/sso/domains/{d}`.
  Sealed client secret (`v1:`), plan/licence gate (`sso`), owner/admin only, audit rows, the
  "only enabled connection" 422.
- SSO public: `/sso/lookup`, `/sso/start`, `/sso/connections/{id}/start`, `/sso/oidc/{id}/callback`.
  Discovery + JWKS caches, PKCE S256, nonce/state, `fr_sso` bind cookie (login CSRF), single-use state,
  `client_secret_basic`/`client_secret_post`, id_token verification (RS/PS/ES/EdDSA), JIT provisioning
  (`ensureUser`, `ensureOrgMember` with the group claim), session (`method = "sso"`) and
  `ee_sso_sessions`, failure redirects as codes with the reason in `ee_org_audit_logs`.
- Enforced SSO: `POST /auth/login` answers 403 `{type:"sso_required", message, sso_url}` for a verified
  domain of an organization that requires it; active owners keep break-glass; `GET /auth/config`
  reports `sso`. The organization and project gates were already ported (`organizations.rs`, `v2.rs`).
- SAML: connections (IdP metadata XML, certificate normalization, SP URLs) and SP metadata are managed
  here; start and ACS answer **501** (the documented `node-saml` exception, migration PRD §16).
- SCIM: tokens (`GET|POST …/scim/tokens`, `DELETE …/tokens/{id}`, SHA-256 hash, prefix, `last_used_at`
  at most once a minute, 401 + `WWW-Authenticate`, plan 403), discovery (ServiceProviderConfig,
  ResourceTypes, Schemas), Users/Groups CRUD with filters (SQL narrowing for the equality lookups),
  pagination, projection, ETags (`If-Match` 412, `If-None-Match` 304), Okta/Entra PATCH, verified
  email domains, last-owner guard, deprovision (memberships + sessions), 409/400/413 bodies, and the
  dashboard group list with member counts.

```
cargo test -p fr-api -p fr-db -p fr-ee   → 223 fr-api unit + 29 Postgres suites (sso 11, scim 11)
                                           44 + 3 fr-db, 56 + 19 + 32 + 9 fr-ee
cargo clippy … -p fr-api -p fr-db -p fr-ee -p fr-api-node --all-targets -D warnings   → clean
cargo check -p fr-api -p fr-db -p fr-ee -p fr-api-worker --target wasm32             → clean
tools/differential/ee.mjs (TS e2e EE_DEV vs Rust node, same Postgres, local test IdP)
  → 38 comparisons, 0 differences (run twice)
```

The differential covers connection create/list/read/update (both directions across the two servers),
domain documents, enforced SSO, `/auth/config`, `sso/lookup`, password refusal and owner break-glass,
a full OIDC sign-in on each server (same groups in `ee_org_members`), and SCIM discovery, user/group
reads across servers, PATCH, 409/412/304/404 bodies.

Remaining: SAML sign-in (TS exception), audit-log *reads* and the role-mapping CRUD routes (separate
blocks), and the dashboard screens.

## 3ar. EE SSO and SCIM routes

15 SSO routes (connections/domains/lookup/start/OIDC callback, enforced SSO, JIT, `fr_sso`, audit) and
22 SCIM routes (tokens, discovery, Users/Groups CRUD/PATCH/filters/ETags/deprovision/role mappings),
with sealed client secrets and real reqwest/Fetch transports.

```
cargo test -p fr-api -p fr-db -p fr-ee → 223 unit + 28 suites (11 SSO + 11 SCIM) + 96 fr-ee
ee differential                       → 38/38 comparisons, 0 differences, 3 runs
```

SAML sign-in remains 501 (agreed exception); audit reads, retention and role-mapping CRUD remain.

## 3as. Assistant real tools and MCP expansion

- `fr-assistant`: `HttpToolExecutor` with 22 reads + 11 writes (approval-gated), project-scoped paths,
  bearer/session auth, reqwest/Fetch transports, compaction. 192 tests.
- `fr-mcp`: 42 tools (39 read + 3 write), charts catalog validation, post support. 75 tests, 6.3 MiB.

Writes whose Rust API routes do not exist yet (product/entitlement/package writes, charts, import
status) still 404 against Rust; approvals are unsigned and audit is per-caller.

## 3at. Performance baseline (loopback, shared machine)

`scripts/bench` compares TS `tsx` e2e vs the Rust release node on the same Postgres and interleaved
requests. Status/JSON match on all six routes.

| Endpoint | TS p50 | Rust p50 | TS req/s | Rust req/s |
|---|---:|---:|---:|---:|
| `/v1/health` | 0.73 ms | 8.76 ms | 1193 | 112 |
| `/v1/subscribers/{id}` | 6.59 ms | 26.95 ms | 123 | 35 |
| `/v1/offerings` | 5.86 ms | 25.81 ms | 166 | 38 |
| products | 2.71 ms | 20.09 ms | 352 | 48 |
| customers | 2.87 ms | 20.43 ms | 330 | 48 |
| metrics | 3.15 ms | 22.34 ms | 311 | 44 |

The dominant cause was visible: the native adapter opened **one Postgres connection per request**
(Hyperdrive pattern) while TS uses a pool.

**Fixed the same day: the native adapter pools.** `fr_db::enable_pooling()` (called by the
`fr-api-node` entrypoint) keeps one `deadpool-postgres` pool per database URL
(`FULLREVENUE_DB_POOL_MAX`, default 10; `FULLREVENUE_DB_POOL_ACQUIRE_TIMEOUT_MS`, default 5000), recycles
each connection with `SELECT 1` (a connection that died or was left in an aborted transaction is
discarded, not reused), and `fr_db::close_pools()` runs after the server drains on Ctrl-C/SIGTERM.
`Client` is now a thin enum that still derefs to `tokio_postgres::Client` and still returns
`tokio_postgres::Transaction`, so no query call site changed. The move gate now drops its connection
before the handler runs: with a pool, a request holding two connections would starve a pool sized to
the concurrency limit. Workers are unchanged (`deadpool-postgres` is a native-only dependency;
Hyperdrive pools there, one connection per request).

Same machine, same script, a later run (load average 8.83; each row interleaves both servers, so
compare within the row rather than against the previous run's TS column):

| Endpoint | Mode | Rust p50 before | Rust p50 after | Rust req/s before | Rust req/s after | TS p50 (same run) |
|---|---:|---:|---:|---:|---:|---:|
| `/v1/health` | sequential | 8.76 ms | 0.89 ms | 112 | 1024 | 0.73 ms |
| `/v1/health` | concurrency 10 | 18.30 ms | 1.96 ms | 463 | 3508 | 2.71 ms |
| `/v1/subscribers/{id}` | sequential | 26.95 ms | 8.86 ms | 34.9 | 84.9 | 9.63 ms |
| `/v1/subscribers/{id}` | concurrency 10 | 45.44 ms | 31.42 ms | 192 | 154 | 42.89 ms |
| `/v1/offerings` | sequential | 25.81 ms | 3.85 ms | 38.2 | 254 | 5.43 ms |
| `/v1/offerings` | concurrency 10 | 45.24 ms | 5.83 ms | 194 | 1545 | 18.20 ms |
| products | sequential | 20.09 ms | 2.01 ms | 47.9 | 489 | 2.44 ms |
| products | concurrency 10 | 36.44 ms | 2.77 ms | 236 | 2978 | 7.27 ms |
| customers | sequential | 20.43 ms | 2.17 ms | 48.5 | 459 | 2.72 ms |
| customers | concurrency 10 | 37.07 ms | 2.88 ms | 235 | 2949 | 7.99 ms |
| metrics | sequential | 22.34 ms | 2.68 ms | 43.7 | 366 | 3.21 ms |
| metrics | concurrency 10 | 41.34 ms | 3.69 ms | 208 | 2391 | 12.78 ms |

Rust is now faster than TS on 11 of the 12 rows. The exception is `/v1/health` sequential, 0.16 ms
behind: the health route still runs the move gate's public-key lookup, which the TypeScript health
route does not. The full report with p95/p99 and the status/body parity check is
`scripts/bench/RESULTS.md`. Proof of the pool itself: `fr-db`'s `tests/pool_pg.rs` (pool off: two live
connections are two backends; pool on: one backend reused across checkouts, a transaction on it, two
concurrent checkouts distinct, `close_pools` refuses further checkouts).

## 3au. Self-host compose smoke

`deploy/docker/docker-compose.rust.yml` (Postgres + one-shot 46-migration job + Rust server, healthchecks,
keys, volumes) and `scripts/rust/selfhost-smoke.sh` pass end to end:

```
/healthz 200, /v1/health 200, /auth/config self-hosted, SDK /v1/subscribers 200 with a public key,
POST /auth/login 200, /v2/products 200 with session and 401 without.
```

The image had to move to `distroless/cc-debian13` (glibc 2.38 from the Debian 13 builder). Cleaned up.

## 3av. Full parity sweep and cutover proxy

- 617 routes captured: dashboard **64/64 pass**; site 520/553 first run, 605/617 after isolated
  re-runs. 12 real gaps, all raw-Markdown/docs rendering (SDK pages, webhook pages, one long H1).
  Report: `prd/rust-migration/PARITY.md`.
- `scripts/rust/cutover-proxy.mjs`: mixed Rust/TS proxy by method/path; **51/51 routing checks**,
  Rust login + metrics + TS charts on one cookie, overview through the proxy **0.0037 %** vs React.

## 3aw. Charts v2 API

All chart endpoints (data/options/customers/CSV), saved charts and annotations CRUD, live vs rollup
source, currency/commission/tax/refund-request loading.

```
cargo test -p fr-api -p fr-db -p fr-charts   → 41 suites green
charts_differential.mjs                       → 109/109 identical (last_computed_at ignored)
```

Rollup builder/tick, per-request FX refresh and streaming CSV remain.

## 3ax. Full Cloudflare Worker packaging

`wrangler.toml`: ASSETS (Leptos dist), Hyperdrive, Assistant DO (SQLite), Email Sending, R2 EXPORTS, Workers AI,
cron every minute, Cloud vars, logs/traces. Worker-build **11.55 MB raw / 3.88 MB gzip**; dry-run upload
accepted all bindings. Workerd smoke: `/v1/health`, `/login` (0.0000 % vs React with SSO), auth login/me,
v2 products (401 without cookie), DO fake chat SSE (28 frames, tool, $1,234 MRR), usage, scheduled event.
R2/AI/email remain placeholders (no adapter/sending route yet).

## 3ay. Native Zola Markdown pipeline

`apps/site-rust` now renders all docs/blog content natively from the docs repo Markdown (import-time
Shiki highlighting, GFM tables/autolinks, slugs, anchors, TOC, docs frame, pagefind):
**285 pages, every one 0.0000 % at 1440 and 390**, including the 12 previously failing pages.
Only non-docs/blog marketing pages remain captured HTML. No 12 real parity gaps remain.

## 3az. Full mixed-stack cutover rehearsal

Proxy routes every ported API to Rust. 64 dashboard pages swept: 47 pixel pass, **33 pages fully Rust,
30 mixed, 0 fully TS**; 252/303 API responses (83.2 %) Rust; smoke 79/79; overview 0.0000 %. The 17 pixel
failures are feature-flag drift (`benchmarks`/`insights_digest` hardcoded false) and a paywall-template
project-name interpolation. 51 TS-only endpoint groups are listed in CUTOVER.md.

## 3ba. AI chat interactions

SSE token painting, Stop/Retry, approval submit/deny, @mentions (customers/offerings/charts), image and
`.storekit` attachments with import. Parity: ai 0.0000 % (1440/390), full tool+Markdown conversation
0.0000 %, overview 0.0000 %.

## 3bb. Catalog/paywall remaining dialogs

Import products, Create with AI, new-product dialogs, virtual-currency grants editor and the paywall
"Use template" flow; template previews now interpolate the live project name (fallback "Premium").
Paywall templates 0.0000 % (1440) / 0.0058 % (390); catalog and paywall regressions 0.0000 %.

## 3bc. Web checkout and cutover flags

- Checkout/pay: hosted-checkout, `/pay` pages, success, redemption `frrt_`, `/pay/api/*`, `redeem_purchase`,
  one-time use, discount counts, email seam. 13/13 differential, 330 tests.
- Feature flags: `/auth/me` benchmarks/insights/enterprise/orgs now configuration-driven; `FULLREVENUE_BENCHMARKS=e2e`
  and digest model gating. Cutover sweep: **63/64 pages pass**, 33 all-Rust / 31 mixed / 0 all-TS, **259/310
  API responses Rust (83.5 %)**, smoke 79/79. Only the paywall-template gap (fixed in the dashboard commit).

## 3bd. Final gate (second full run)

`scripts/rust/check.sh` exits 0: **1332 tests across 85 test binaries**, fmt/clippy/wasm/dashboard build
green (dashboard wasm 8.14 MB raw / 3.01 MB gzip). Route coverage **175/950 (18.4 %)**: /v1 20, /v2 122,
/auth 5, other 28. Cutover rehearsal: 63/64 pages pass, 33 all-Rust/31 mixed/0 all-TS, 83.5 % API
responses Rust; the last page (paywall templates) was fixed after the sweep.

## 3be. Remaining v2 API wave

Account/auth (31 routes: signup, 2FA/TOTP, sessions, OAuth tokens, prefs, Stripe, FX, invites,
password/email, delete), settings/audit (audit+exports/retention, brand, fonts/media, blocked,
verified metrics, collaborators/invites, project root, role mappings), integrations catalogue/partners,
project auth providers/token test/identities, app sub-resources, lifecycle (customer center, support,
retention, refund control, payment recovery, win-back), AdMob OAuth/SSV + Apple Search sync + benchmark
job, R2/disk/S3 archive stores + real move transports/ticks.

```
cargo test -p fr-api -p fr-db -p fr-ee -p fr-api-worker -p fr-api-node → 536 passed, 0 failed
clippy -D warnings + wasm32 checks → clean
route coverage → 247/950 (26.0 %)
```

## 3bf. Cutover rehearsal after the API wave

**64/64 dashboard pages pass** (all ≤0.1 %, 4 residuals 0.0026–0.0052 %). **52 pages fully Rust, 12 mixed,
0 fully TS**; **292/310 API responses Rust (94.2 %)**; smoke 170/170; overview 0.0000 %. Remaining TS
responses: AI conversations/insights, integrations exports, store_prices, virtual_currencies, product_edits.

## 3bg. API wave 2 — SDK, AI, product edits, billing, integrations, REST v1

- SDK v1 rest: attributes, currencies, customer center/tickets, offers/eligibility, rcbilling products/checkout,
  customer aliases, assets, verified metrics (HTML/metrics/OG PNG), share cards.
- AI conversations API: status/settings, conversations/SSE/approve/stop/stream/mentions/files, assistant
  runtime in `AppState`; Postgres transcript/usage/approvals.
- Product edits (StoreKit CSV validate/export/commit/retry), funnel publish/analytics/preview, paywall
  validate/templates; chart shares pending.
- Stripe Connect OAuth/Account Links, Cloud billing page/checkout/portal/webhook/meter, OAuth token/revoke/JWKS,
  metrics revenue, customer invoices, exports alias.
- 36 integration partners' payload builders + delivery worker + fan-out/ticks; REST v1 actions (promotional
  grants, overrides, delete, cancel/defer/extend/refund), remote config container, SDK events stored.
- Tests: **817 passed** across fr-api/fr-db/fr-ee/fr-assistant/worker/node; clippy/wasm clean.
- Coverage: **323/950 (34.0 %)**.

## 3bh. Live route probe and remaining gap

`tools/inventory/scan.mjs` now expands each route file's local path constants, so `ROUTES.md` carries
absolute paths; `tools/inventory/gap.mjs` diffs them statically against the Rust router; and
`tools/inventory/probe.mjs` calls a running server for every one (a bare 404 is unregistered, any other
answer — 401/400/422/500 — proves the router matched). The probe is authoritative where routes are built
with `format!`.

```
probed 568 unique method+path pairs: 461 answered (81.2 %), 107 unregistered
cloud build missing 160: the 53 extra are the organization/SSO/SCIM routes, mounted only with the
enterprise extension and correctly present when `FULLREVENUE_EE_DEV=true`.
```

The 107 were grouped into four blocks (customer actions, catalog writes, public lifecycle/checkout,
account/apps/import) and are being ported. `GAPS.md` keeps the static view; `PROBE.md` the live one.

## 3bi. Route completion wave — chart shares, data exports, store actions, customer actions, account/apps/import

- Chart shares: signed `cs_` links, 200-link cap, snapshot + PNG card, public HTML/SVG/OG pages, ETag/304,
  410 after revoke (16 chart unit tests + Postgres suite).
- Data exports: the real feature replaces the archive alias — CRUD, six-table column catalog, run/check,
  runs paging, signed email download, sealed credentials, S3/R2/GCS-HMAC/Azure check over `ExportTransport`
  (AWS SigV4 vector), zod-exact validation. Execution runner is the next block.
- Store actions: Amazon RVS client + receipt route, real Galaxy Store client wired into v1 and v2 actions
  (cancel/revoke/refund read the chain back).
- Customer actions: 27 v2 routes (grant/revoke/assign, transfer, attributes, aliases, customer center,
  win-back, subscription/purchase reads, cancel/extend/refund, management URL, test purchases, events),
  22 Postgres test sections.
- Account/apps/import: `/v2/overview`, project list/create, credential verification (Apple/Play/Stripe),
  mass extend, store_kit_config, import v2, AI first-sale/insights/storekit, all with 8 Postgres tests.
- Router merge in `lib.rs` for overview/apps/import; Galaxy wired into the customer actions after the
  store block landed.

Static inventory: **409/950 registered (43.1 %)**; static gap **67**, the rest covered by the live probe
below (format!-built AI paths and the blocks still landing).

## 3bj. Route completion: public lifecycle, catalog writes, export runner, sign-in, BigQuery

- Public lifecycle: recovery flows, win-back pixel/unsubscribe, Apple retention JWS, Intercom canvas, pay host
  (checkout/discount/events/redemption/success/cancel) — Postgres suite plus a root catch-all regression test.
- Catalog writes: offering archive/duplicate, packages, attach/detach, product prices and Test Store prices,
  currencies, ownership transfer, web domain — Postgres suite.
- Export runner: queue → claim (lease) → six-table keyset paging → CSV → S3 multipart/GCS-HMAC/Azure/email
  → finish cursor/retry/prune, wired into the Node interval and the Worker cron; 1,207-row paging and retry tests.
- `POST /v1/auth/login` and `/auth/login` with a key (dispatch), full provider verification and linking.
- BigQuery: scope-aware assertion/cache in `fr-stores`, adapters in Node and Worker, 14 OAuth tests.

**Live probe: 568 / 568 TypeScript routes answered by the Rust router** (0 unregistered).

## 3bk. Full mixed cutover rehearsal — 64 pages × 2 viewports

Full surface, one seeded Postgres, TypeScript e2e on 5299, Rust release node on 8199, mixed proxy on
8095, Leptos dist on 8092 (all commands and the per-page table in `CUTOVER.md`).

- Probe against the live node: **562 / 568 answered**; the 6 are 3 SSO redirects (the probe follows
  the 303 to `/login`, a non-Rust path), the 2 root custom-pay-host shapes (`/pay/:project/:slug` is
  mounted instead) and TS's `ALL /v2/*` catch-all.
- **Fixed a real harness bug**: the proxy expanded only `*` in the probe table, never `:param`, so 446
  of 450 parameterised patterns could not match and the "primary authority" was inert. With both
  expanded, AI, product edits, store prices, chart shares, integrations exports, funnel
  analytics/publish, `paywalls/validate`, `metrics/revenue` and store-product import moved to Rust.
- Sweep 1440×1000 + 390×844: **127 / 128 captures pass** the 0.1 % budget; 620 API responses, **616
  Rust (99.35 %)**, 4 TypeScript (2 per viewport: the virtual-currency list), **all 200**. 62 pages
  fully Rust, 2 mixed, 0 fully TS (was 52/12/0).
- Smoke: **192 / 192 checks pass**, including 141 routing decisions and `overview` at 0.0000 %.
- One regression: `app-detail` 390×844 **0.1513 %**. Diff is confined to the breadcrumb (x 102–238,
  y 24–35): React ellipsizes `Scan… / Ap… / Test Sto…`, Leptos drops the middle crumb and shows
  `Scanner / Test Store`. All 6 API calls on the page are Rust 200s and 1440×1000 is 0.0000 %, so it
  is a Leptos narrow-viewport render difference, not the proxy or a response field.

## 3bk. Cutover rehearsal at the complete route surface

64 pages at 1440×1000 and 390×844: **128/128 within 0.1 %, 62 pages fully Rust, 2 mixed, 0 TS**;
616/620 API responses Rust (99.35 %); smoke 192/192. The single regression (`app-detail` 390×844,
0.1513 %) was the Leptos breadcrumb hiding its middle crumb (`cat-crumb-up`) where React renders a plain
link; removing those classes made it **0.0000 %** at both viewports.

Two harness defects were fixed first: the probe wrote `:param` while the proxy expanded only `*`
(446/450 patterns could never match), and the inventory scanner ignored routes built on a local
constant (`r.get(P, …)`), hiding every collection's list/create pair. The inventory is now 1008 routes
and the probe fails loudly when the server is down.

## 3bl. Last missing routes

The probe-driven audit (after fixing the scanner's bare-constant blind spot) found ten routes still absent:
project purchases/subscriptions lookups, the in-app currency list/create and its archive/unarchive actions,
and archive/unarchive for products and entitlements. All ten are ported with a Postgres suite
(`catalog_lists_postgres`), including zod-order validation, duplicate 409, grant checks and the state
transitions.

## 3bm. Final cutover rehearsal — every dashboard call on Rust

Full rehearsal at `525cff94` (clean tree, Postgres 59063, TS e2e 5299, Rust release 8199, proxy 8095,
Leptos 8092, probe regenerated first): **128/128 captures within 0.1 %** at 1440×1000 and 390×844,
**64 pages fully Rust, 0 mixed, 0 fully TS**, and **620/620 API responses served by Rust, all 200**
(the 4 virtual-currency calls from 3bk moved to Rust, as did store products and the chart/public
routes). Smoke **192/192**, 141 routing decisions, `overview` 0.0000 %. Five pages keep sub-budget
residuals (`settings-verified` 0.0118 %, `settings-collaborators` 0.0112 %, `paywall-templates`
0.0106 %, `settings-ai` 0.0037 %, `customer-detail` 0.0031 %); nothing exceeds 0.1 %. The probe now
reports **612/626**, not 626/626, because it stopped counting **405 Method Not Allowed** as a
registration (the path exists, the method does not — trusting that sent `POST /products` to Rust and
answered 405) and stopped following 3xx (so `/sso/start` registers on its 303). The 14 remaining are
11 catalog/customer mutation methods, the 2 root custom-pay-host shapes and TS's `ALL /v2/*` catch-all;
none is reached by the dashboard. Commands and the per-page table are in `CUTOVER.md`.

## 3bn. Final rehearsal with the plan gate and catalog mutations

At `56fa5931` (clean tree, strict probe **626/626**, 0 unregistered): 64 pages × 1440×1000 and
390×844 give **128/128 captures within 0.1 %**, **64 pages fully Rust / 0 mixed / 0 TS**, **620/620
API responses served by Rust, all 200**, smoke **192/192** with `overview` at 0.0144 %. Six pages
keep sub-budget residuals (max `customer-detail` 0.0190 %, time-dependent "last seen" text). The
plan gate added in `9751f66c` is **off** in the rehearsal because neither side runs as Cloud (the
TypeScript e2e `createApp` has no `edition`; the Rust node no `FULLREVENUE_EDITION`), and the e2e seed
creates **no billing account**, so the project is stage `building` — running the Rust node as
Cloud + Stripe with the same seed leaves every gated read at 200. With a paused owner row (plan
`none`, live 20 days ago, grace ended 6 days ago) Rust Cloud and TypeScript Cloud on the same
database both answer **402 `plan_required`** with the same message for `metrics/overview`,
`charts/mrr`, `customers`, `transactions` and `ai/conversations`, and both keep catalog, paywall
reads and `environment=sandbox` at 200. So no e2e page can be gated into a 402, and the gate matches
TypeScript when it is on. Commands, the gate comparison table and the per-page table are in
`CUTOVER.md`.

## 3bo. Cross-backend rehearsal — Rust API on SQLite, same data as Postgres

The React baseline was seeded in Postgres and the exact database copied into SQLite with
`tools/d1/import.mjs --verify` (**19,159 rows, 133 tables, row counts and sha256 row digests all
match**), then the Rust node ran with `FULLREVENUE_DATABASE_URL=sqlite:…` (build with
`--features sqlite`; a `postgres://` URL is refused at first use with "this build stores data in
SQLite"). Result: **128/128 captures within 0.1 %**, **64 pages fully Rust / 0 mixed / 0 TS**,
**620/620 API responses served by Rust on SQLite, all 200** (no 500, no 402), smoke **192/192**,
`overview` 0.0000 % through the proxy and 0.0000 % again with the SPA pointed straight at the Rust
node. Probe on SQLite: **626/626**. The same six pages keep the same sub-budget residuals as the
Postgres run (max `settings-verified` 0.0118 %), and sorted-key JSON for products, customers, apps,
offerings, entitlements, virtual currencies and store prices is byte-identical between the two
backends. Commands, import/verify output and the per-page table are in `CUTOVER.md`.

## 3bp. Final verification — SQLite backend on the finished tree

At `5ef4b32d` (clean tree; `scripts/rust/check.sh` green before the caches were wiped, so the build was
cold: 8m02s): the React e2e seed was copied into SQLite with `tools/d1/import.mjs --verify` (**133
tables, 19,201 rows, row counts + sha256 row digests ok, foreign keys ok**), the Rust node ran with
`FULLREVENUE_DATABASE_URL=sqlite:…` (626/626 probes), and the 64-page sweep at 1440×1000 and 390×844
gave **128/128 within 0.1 %**, **64 pages fully Rust / 0 mixed / 0 TS**, **621/621 API responses
served by Rust, all 200** (no 500, no 402), smoke **192/192**, `overview` 0.0000 % through the proxy
and 0.0000 % again with the SPA pointed straight at the Rust node. To keep the data identical on both
sides the week's digest was generated on the TypeScript server (`POST /__jobs/insights`) **before**
the import: without it the Rust node's minute tick generates its own digest in SQLite and `overview`
shows **1.5513 %** (React empty state vs Leptos digest) — a data-state difference, not a render one.
One capture flake was seen and re-tested: 28 narrow-viewport pages rendered in the fallback font in
one sweep (stored Leptos image is not Manrope), and both the recheck and the final sweep are
0.0000 %; the harness's font wait can resolve before the SPA applies Manrope. Commands, import output
and the per-page table are in `CUTOVER.md`.

## 3bq. Delivery kick, store caches, Amazon/Galaxy credential status

- **Kick** (`crates/fr-api/src/kick.rs`): `fr_api::kicks(method, path, status)` mirrors every
  TypeScript `deps.kick?.()` call site (receipts, logIn/alias, sign-in, REST v1 store actions, store
  notifications, web checkout and hosted pages, v2 customer actions, integration and webhook
  tests/retries, test purchases, imports, project moves, AdMob SSV). The Worker runs the gate hold
  (Cloud billing) and the delivery halves of the tick on `ctx.wait_until` after such a response; the
  self-hosted binary wakes a `Notify`-driven task. Both delivery paths claim under a lease, so a
  kicked run beside the cron never sends twice. Tests: `kick::tests` (every TS site kicks; reads,
  failures and other writes do not).
- **Caches**: SNS signing certificates are reused 24 h once they verified a message; Galaxy access
  tokens 50 min (`fr_stores::galaxy::GalaxyTokenCache`, renewed past the cache after a 401), both in
  `AppState` (one per Worker isolate / process). Tests: `a_cached_access_token_is_reused_for_fifty_minutes`,
  `a_refused_token_is_renewed_once_past_the_cache`, and the Amazon notification test asserts one
  certificate fetch for three messages.
- **Credential status**: Amazon RVS 496 and Samsung refusing the service account mark
  `apps.credentials_status = 'failing'` with the store message (`recordCredentialFailure`). Tests:
  `amazon_refused_shared_key_records_the_credential_failure`,
  `galaxy_refused_service_account_records_the_credential_failure`.

## 3br. Postgres retired from the Rust stack (2026-12-04)

The Rust workspace has two database backends, chosen by target: rusqlite on native builds
(self-host, every test) and D1 on wasm32 (the production Worker). The TypeScript server keeps its
Postgres until cutover; `tools/d1/import.mjs` reads it once to fill D1.

Removed: `tokio-postgres`, `deadpool-postgres`, `bytes`; `fr_db::connect` (pool), the Drizzle
Postgres migrator and its tests (`migrate_pg.rs`, `pool_pg.rs`); `Param::to_postgres`,
`QueryError::Postgres`, the `sqlite`/`d1` cargo features and every `if sqlite { … } else { … }`
dialect branch (the SQLite side kept); the Worker's Hyperdrive binding and `GET /db`; the Postgres
test backend in `fr-test-support`; the 36 Postgres seeds and `tools/d1/seed.mjs`; the 18 per-block
`crates/fr-api/tests/*_differential.mjs` scripts, which needed the Rust server on the TypeScript
server's Postgres (their results stay in the block entries above; parity now runs TypeScript on
Postgres against Rust on an `import.mjs` copy, `tools/differential/README.md`).

Changed: the 45 `tests/*_postgres.rs` suites are `tests/*.rs` on SQLite; the self-hosted binary
applies `migrations_sqlite` at startup (116 tables, 133 with the enterprise extension; an initialised
file is left alone); `deploy/docker/docker-compose.rust.yml` has one service and a SQLite volume, no
`db`/`migrate`; `scripts/rust/selfhost-smoke.sh` seeds through a throwaway Python container on the
volume; `.github/workflows/rust.yml` checks the whole Worker for wasm32.

Fixed on the way: `web_domain::is_unique_violation` only recognised the Postgres error, so a
duplicate on SQLite/D1 fell through as a server error instead of the conflict answer; it now uses
`fr_db::models::is_unique_violation`.

Gate (`/tmp/opencode/rd-target-sqlite`): `cargo fmt --all --check`, `cargo clippy --workspace
--all-targets -D warnings`, `cargo test --workspace` **124 test binaries, 1,814 passed, 0 failed**
(2 ignored), `cargo check --target wasm32-unknown-unknown` for fr-core, fr-db, fr-api, fr-stores,
fr-charts and fr-api-worker. Self-host binary on a fresh file: `/healthz` 200, `/readyz` 200,
`/auth/config` self-hosted, 116 tables created, restart on the same file clean. Not run: the Docker
image build and `selfhost-smoke.sh`.

## 3bs. Store notification forwarding (`apps.notification_forward_url`)

Sources: `apps/server/src/stores/forward.ts` (`forwardStoreNotification`), the Apple `forward()`
(`stores/apple/notifications.ts`) and the Google `forward()` (`stores/google/notifications.ts`).

- **After the answer** (`crates/fr-api/src/deferred.rs`): the router has no execution context, so a
  handler puts its background work in the response (`Deferred`, a response extension) and each
  adapter drains it with `fr_api::take_deferred`: the Worker's `fetch` hands each job to
  `ctx.wait_until`, the self-hosted binary's middleware `tokio::spawn`s it. A job opens its own
  database connection and sends through `AppState::export_transport()` (`Send` on every target).
- **The forward** (`crates/fr-api/src/store_forward.rs`): the raw body, `POST`, and the answer's
  status (0 for a send error) written to `store_notifications.forward_status`.
  `forward_store_notification` puts the URL through `outbound_url_problem` (strict on Cloud; a
  refused URL records 0 without a request) and sends `content-type: application/json` overridden
  by the store's headers: Amazon `text/plain; charset=UTF-8` + `x-amz-sns-message-type`, Galaxy the
  request's content type (default `text/plain`), Paddle `paddle-signature`, Stripe
  `stripe-signature` (its own endpoint and the Connect endpoint). Apple (the request's content type,
  default `application/json`) and Google (`application/json`) have no guard, as in the TypeScript.
  A deployment with no transport records nothing and logs once.
- **When**: as in the TypeScript, Amazon, Galaxy, Google, Paddle and Stripe forward only a row this
  delivery inserted. `fr_db::notifications::Recorded::Fresh` became `Inserted` and `Retried` (a
  failed row reset in place, or one pruned under the request), so a retry is processed again but
  not forwarded again, and the reset keeps the first forward's `forward_status` (the TypeScript
  never clears it). Apple stores every delivery under a new id in the TypeScript and forwards each
  one, so Rust forwards each Apple delivery too (new, retried, a replay of a processed one, and a
  rejected request within the rejected-request limit). Rejected requests of the other stores are
  never forwarded. Roku has no Rust notification route, so it has no forward.
- **Not ported** (OPEN.md row 5): the shared transports follow redirects and time out after 60 s,
  where the TypeScript records a 3xx unfollowed (`redirect: "manual"`) and gives up after 10 s.

Tests: `deferred::tests` (jobs travel in the response, append, run once taken),
`store_forward::tests` (header merge); `store_notifications::tests::amazon_new_messages_are_forwarded_once`,
`amazon_refused_forward_url_records_no_answer`, `galaxy_new_notifications_are_forwarded_once`;
`tests/paddle_webhooks.rs` `a_new_event_is_forwarded_once_with_its_signature`,
`a_retried_event_is_not_forwarded_again`, `a_refused_forward_url_records_no_answer_without_a_request`,
`a_rejected_event_is_not_forwarded`; `tests/stripe_notifications.rs`
`a_new_stripe_event_is_forwarded_once_with_its_signature`, `a_retried_stripe_event_is_not_forwarded_again`,
`a_refused_stripe_forward_url_records_no_answer`; `tests/google_notifications.rs`
`google_notifications_are_forwarded_once_per_message` (duplicate and outage retry not forwarded
again, a private URL on Cloud still sent); `tests/apple_notifications.rs`
`apple_notifications_are_forwarded_with_their_content_type` (replay and rejected request
forwarded). The in-process helpers drain and await the deferred jobs, like `flushStoreForwards()`.

Gate (`/tmp/opencode/rd-target-fwd`): `cargo fmt --all --check`, `cargo clippy --workspace
--all-targets -D warnings`, `cargo check --target wasm32-unknown-unknown -p fr-api-worker -p fr-api
-p fr-db`, `cargo test -p fr-api -p fr-db -p fr-api-node -p fr-api-worker` **69 test binaries plus
doc-tests, 734 passed, 0 failed**.

## 3bt. Replaced chains end with PRODUCT_CHANGE; Paddle receipt tokens (OPEN #8, #10)

**#8, replaced chains.** The shared verified-purchase shape (`fr_stores::apple::VerifiedSubscription`)
has `replaces_store_key` and `replaced_expires_date` (`stores/types.ts`). The receipt pipeline ports
`applyReplacement` (`services/purchases.ts`): when a purchase names another chain of the same store,
that chain ends at `min(old end, new original purchase date, replaced end)`, its grace, billing issue
and resume date are cleared, it renews into the new product, `expired_event_at` is set (no
EXPIRATION later), and one PRODUCT_CHANGE for the old product is recorded on the old chain's
customer (no `new_product_id`, the old app id, idempotent on the payload's ids; no event when the
product and plan did not change). The fields are set where the TypeScript sets them: the Play
notification sync (`linkedPurchaseToken` of a stored chain, the replaced token's expiry re-read with
`replacedInfo`, else the link is dropped), the Play order restore (`verifySubscription`), and the
Amazon `SUBSCRIPTION_MODIFIED_IMMEDIATE` notification (`cancelledReceiptId`, only a chain of the
same customer, the event time as the replaced end). The App Store never sets it: an Apple upgrade
keeps its `originalTransactionId`, so its PRODUCT_CHANGE is derived on the chain itself and was
already ported (`apple_notifications` tests). New in `fr_db::purchases`:
`end_replaced_subscription`, `product_change_recorded`.

**#10, Paddle receipts.** `POST /v1/receipts` on a `paddle` app ports `paddleStore.verify` /
`purchasesForToken`: `sub_…` reads the subscription and its newest transactions, `txn_…` reads the
transaction (canceled → 400, draft/ready → 503, billed/past due without a subscription → 503, a
subscription's transaction → its subscription, else its one-time items), anything else is 400. The
stored period (transaction, start, price) feeds `mapSubscription`. Errors follow `paddleReceiptError`
+ `toRCError`: not found/invalid 400 `7103` (`Paddle: …`), refused key 500 `7101` (`Paddle
credentials problem: …`, and the app is marked failing as `withCredentialHealth` does), Paddle
down/rate-limited or no transport 503 `7101`, not paid yet 503 `7101` (`… Post it again once Paddle
reports the payment.`), no key 500 `7101`; a sealed key that cannot be opened is 500 before the token
is read. `mergeStoredState` is ported for every receipt store it names (Amazon, Stripe, Paddle,
Roku, Galaxy), so a re-post keeps a refund and the first billing issue/cancellation seen; it also
applies to Amazon receipts, which skipped it before.

Tests mirrored: `paddle.test.ts` "POST /v1/receipts with X-Platform: paddle" (all five) and "Paddle
receipts keep what notifications recorded" → `crates/fr-api/tests/paddle_receipts.rs` (6 tests,
seed `tests/sqlite/paddle_receipts_seed.sql`); `google.test.ts` "upgrade: the new token is its own
chain … PRODUCT_CHANGE and ends" and "a replacement notified before the device posts it" →
`google_notifications.rs` `an_upgrade_ends_the_linked_chain_with_product_change`; `amazon.test.ts`
"an immediate tier change … ends the old chain with PRODUCT_CHANGE" and "… never ends another
customer's chain" → `store_notifications_tests.rs`
`amazon_immediate_tier_change_ends_the_old_chain_with_product_change`. The refund re-post test fails
(REFUND_REVERSED) with `mergeStoredState` disabled.

Found, not closed: `POST /v1/receipts` verifies Test Store, Amazon and Paddle only (App Store, Play
Store, Stripe, Roku and Galaxy answer 501 `7662`), now OPEN #15; Amazon receipts still do not mark
refused credentials (`withCredentialHealth`) on that route.

Gate (`/tmp/opencode/rd-target-gap810`): `cargo fmt --all --check`, `cargo clippy --workspace
--all-targets -D warnings`, `cargo check --target wasm32-unknown-unknown` for fr-api-worker, fr-api,
fr-db and fr-stores, `cargo test -p fr-api -p fr-db -p fr-stores` **1,086 passed, 0 failed** (1
ignored).

## 3bu. Access rules on the SDK paths (OPEN #19)

Sources: `apps/server/src/repo/access.ts` (`accessOf`) and its use in `repo/customers.ts`
`loadState`, which every SDK customer-info answer is built from.

- `fr_db::customers::access_of` is `accessOf`'s one query: the project's `sandbox_testing_access`,
  whether any alias of the customer is in `blocked_customers`, and whether any alias is in
  `projects.sandbox_testers` (a JSON array, read with `json_each` on SQLite/D1). Sandbox purchases
  count for `anybody`, for an allowlisted alias under `allowlist`, never under `nobody`; a missing
  project is full access (the TypeScript's `{}`).
- `sdk::customer_state` (the `loadState` port) now sets `CustomerState.access`, which
  `fr_core::compute_entitlements` already applied. That one function feeds every SDK answer the
  TypeScript builds with `loadState`: `GET /v1/subscribers/{id}` (public and secret key), the logIn
  answer, `POST /v1/receipts` (`receipts.rs` calls `sdk::customer_state`, so it needed no edit),
  `redeem_purchase` and the REST v1 subscriber answer. Offerings targeting already applied access
  (`fr_db::customers::build_context` → `sdk_context`), as `activeEntitlementKeys` does.
- Purchases stay listed under `subscriptions`; only `entitlements` change, as in the TypeScript.

Tests mirrored from `project-settings-tabs.test.ts` ("sandbox testing access", "blocked customers",
the SDK assertions) → `crates/fr-api/tests/sdk_access.rs`:
`sandbox_testing_access_decides_whether_sandbox_purchases_unlock` (anybody, allowlist with an
allowlisted alias reached through logIn, nobody, production purchases unaffected, receipt and
secret-key answers) and `a_blocked_app_user_id_loses_every_entitlement_and_keeps_its_purchases`
(public and secret key, a new receipt, a blocked alias blocks the whole customer, unblock restores).
The v2 and currency halves of those TypeScript tests were already covered by the dashboard path.

Left: the `receipts.rs` module comment still lists access among its gaps (left untouched while
another change edits that file).

Gate (`/tmp/opencode/rd-target-sdkauth`): `cargo fmt --all --check`, `cargo clippy --workspace
--all-targets -D warnings`, `cargo check --target wasm32-unknown-unknown -p fr-api-worker -p fr-api
-p fr-db`, `cargo test -p fr-api -p fr-db` **701 passed, 0 failed** (71 test binaries).

## 3bv. Subscriber tokens on the SDK surface (OPEN #18)

Sources: `apps/server/src/services/auth.ts` (`isSubscriberToken`, `resolveKey`) and
`apps/server/src/routes/sdk.ts` (the `sdkAuth` middleware, `pinSubscriber`, `subscriberOf`,
`IAM_PATHS`, the spend, and the subscriber checks in the attributes read, the ticket and the
events routes).

- **`resolveKey`** (`crates/fr-api/src/sdk_auth.rs`): subscriber tokens first — `frat_…` from v2
  `authenticate` or a compact JWT from FullRevenue Auth sign-in (the exact TypeScript pattern) — by
  SHA-256 in `subscriber_tokens` joined to `apps` (`fr_db::models::subscriber_token_by_hash`), then
  `sk_` keys in `api_keys`, then app public keys. A token answers with its own project and app,
  kind public, and its app user id. `sdk::authorize` uses it: an unknown subscriber-shaped key is
  401 `7224` "The access token is not valid. Sign in again.", any other unknown key 401 `7225`.
  `identity.rs` (Auth sign-in refuses a token as the app key) now shares the exact pattern; the v2
  middleware answers a token 403 like a public key (an unknown one stays 401); the move gate finds
  a token's project.
- **`pinSubscriber`** (`sdk_auth::subscriber_gate`, a `route_layer` on the SDK, offerings and
  receipts routes; store notifications are merged after it, as `app.ts` mounts them before the SDK
  router, and a Google push carries its own JWT): health paths skipped; then the token must be
  known, unexpired (`expires_at <= now` is expired, "The access token has expired…"), and a
  `/(rcbilling/)v1/(subscribers|customercenter)/{id}` path must name its app user id (decoded twice,
  as the handlers read it; the user-less POSTs `identify`, `redeem_purchase` and the ticket route
  excepted). `POST /v1/receipts`, `identify`, `redeem_purchase`, `/v1/offers` and `…/alias` have
  their body's `app_user_id` and `new_app_user_id` (any present value, `null` included, as
  `String(v)` decoded once) checked too; the body is read once and handed on. Every refusal is 401
  `7224` "The access token belongs to another app user id."
- **IAM paths**: the 15 `/v1/customer/*` and `/rcbilling/v1/customer/*` routes call `subscriberOf`
  (an app key keeps the handler's 401 `7224`), rewrite the path to the matching
  `/v1/subscribers/{encodeURIComponent(id)}` route, re-run the path pin on it (as `r.fetch` re-runs
  the middleware), and call that route's handler with the query, headers and body as sent.
  `POST /v1/customer/virtual_currencies/spend` is ported: 7226 for adjustments that are not a
  non-empty object of positive whole amounts up to 2,147,483,647 or name an unknown currency, the
  atomic `fr_db::sdk_surface::spend_currencies` batch, 422 `7000` "Balance of X is N; spending M
  would take it below zero.", once per `Idempotency-Key` (`sdk:` + 200 UTF-16 units), the balances
  as the answer.
- **Handlers**: `GET /v1/subscribers/{id}/attributes` accepts a token; a Customer Center ticket
  sent with a token is filed for the token's app user id; `POST /v1/events` keeps only events whose
  `app_user_id` is exactly the token's.

Tests mirrored from `v2-remaining.test.ts` "subscriber tokens (authenticate)" (all four that touch
the SDK) and the access-token reads of `identity-auth.test.ts` → `crates/fr-api/tests/
sdk_subscriber_tokens.rs`: `the_customer_paths_answer_for_the_tokens_app_user_id` (same body as
`/v1/subscribers/{id}`, offerings, attributes write and read, currencies, Customer Center,
rcbilling products and offering products, health report, intro and restore eligibility, the ad
reward poll of `ads.test.ts`, an own receipt), `a_token_is_pinned_to_its_app_user_id_and_its_hour`
(every refusal of the TypeScript test, the double-encoded ids, events filtered, an app key on IAM
paths, expiry at one hour, unknown token, 403 on v2), `a_token_is_revoked_when_its_customer_is_deleted`,
`the_spend_is_all_or_nothing_never_below_zero_and_once_per_key` (the TypeScript's six concurrent
spends run one after another: SQLite has one writer), and
`auth_access_tokens_resolve_by_hash_and_tickets_are_filed_for_the_token_user`; unit tests in
`sdk_auth::tests` (the token pattern, the path and body pins).

TypeScript behaviour ported as is and worth a look: a token for an app user id that contains a
literal percent escape (`a%20b`) is refused on the IAM paths, because the rewritten path is decoded
twice and no longer names the same id; an app user id is compared after decoding, so a token for
`a b` also answers for the path segment `a%2520b`.

Gate (`/tmp/opencode/rd-target-sdkauth`): `cargo fmt --all --check`, `cargo clippy --workspace
--all-targets -D warnings`, `cargo check --target wasm32-unknown-unknown -p fr-api-worker -p fr-api
-p fr-db`, `cargo test -p fr-api -p fr-db` **709 passed, 0 failed** (72 test binaries).

## 3bw. Store receipts on `POST /v1/receipts`: App Store, Play Store, Stripe, Galaxy (OPEN #15)

`POST /v1/receipts` now verifies every store the TypeScript `stores` map verifies except Roku. Each
store has its own module behind the dispatch in `crates/fr-api/src/receipts.rs`. A refusal caused
by the app's credentials goes through `withCredentialHealth`/`credentialFailureOf`
(`receipts::with_credential_health`, `credential_failure_of`), which marks the app `failing` and
then answers the error unchanged. The app is opened with `withStoreSecrets` (500 when a sealed key
cannot be opened) for Play, Stripe, Paddle and Galaxy, and with `withStoreSecretsOrNone` for the App
Store.

**App Store** (`apple_receipts.rs`, `stores/apple/index.ts`). The `fetch_token` can be one of three
things:

- **A StoreKit 2 signed transaction.** It is verified against Apple's roots or the app's Xcode
  certificate, and the bundle id is checked.
- **An Xcode StoreKit test receipt.** This is base64 JSON of local JWS. It is trusted only with the
  app's StoreKit test certificate, and it is always sandbox.
- **A StoreKit 1 app receipt.** The PKCS#7 payload parser is new in
  `fr_stores::apple::receipt`, ported from `asn1.ts` and `receipt.ts`.

With the app's In-App Purchase key, the App Store Server API is the source of truth:

- The history is paginated and is followed by the subscription statuses. A production 404 retries
  the sandbox.
- Statuses 3 and 4 are billing issues.
- If Apple does not know a verified StoreKit 2 transaction yet, it is granted from the signed
  transaction.

Without a key, a StoreKit 1 receipt is refused with 500 `7234`, unless `allow_unsigned_receipts` is
set. In that case the latest period of each chain is mapped, along with the one-time purchases.

The errors are:

| Case | Answer |
|---|---|
| Unprovable device input | 400 `7103` |
| An unverifiable Apple payload, an outage, a network failure or a rate limit | 503 `7101` |
| A missing, incomplete or refused key | 500 `7234` (new `SdkError::AppleKeyProblem`) |

`fr_stores::apple::AppStoreServerApi` is not used, because its future is not `Send` on wasm32 (the
JWT cache sits behind a `RefCell`). The same requests, JWT and status classification are shaped over
the injected `AppleGateway`.

**Play Store** (`google_receipts.rs`, `stores/google/index.ts`).

- The product and base plan come from `product_ids` / `platform_product_ids`. The catalog decides
  between a subscription and a one-time product.
- An unknown product is tried as a subscription, then as a product.
- Pending purchases are 503. A cancelled pending purchase is 400.
- `linkedPurchaseToken` sets `replaces_store_key`, and `replacedInfo` sets `replaced_expires_date`,
  so the replaced chain ends with PRODUCT_CHANGE when the device posts.
- Unacknowledged subscriptions and non-consumables are acknowledged. A failed acknowledgement is
  logged, not fatal.
- `toRCError`: an invalid token is 400 `7103`. A credentials problem or an outage is 503 `7101`, and
  a credentials problem marks the app failing.
- The generic purchase shape carries neither the auto-resume date nor the cancel survey answer, so
  they are written after the purchase is applied, as the notification sync does.

**Stripe** (`stripe_receipts.rs`, `stores/stripe/index.ts`).

- A `sub_…` token is read with the stored paid period (`storedPeriod`).
- A `cs_…` token is read as a session: in subscription mode its subscription, in payment mode its
  one-time items keyed by the PaymentIntent.
- `stripeReceiptError` + `toRCError`:
  - not found or invalid is 400;
  - not paid yet, Stripe down or rate limited is 503;
  - a refused key is 500 and marks the app failing;
  - no key is 500 (not marked).
- `fr_stores::stripe::Catalog` is now implemented for the receipt catalog.

**Galaxy** (`galaxy_receipts.rs`, `stores/galaxy/index.ts`).

- The receipt API proves the purchase. Another package's purchase is 400.
- A subscription receipt also reads the Developer API with the service account. Items need no
  service account.
- `toRCError`:
  - unknown is 400;
  - a refused service account is 500 and marks the app failing;
  - Samsung down is 503;
  - no service account is 500 (not marked).

**Roku** still answers 501 `7662`. Rust has no Roku client (no `fr_stores::roku`, no transport seam, and no Roku push route either),
so there is nothing to call.

TypeScript behaviour ported as is, and flagged:

- `credentialFailureOf` treats every `7234` as refused credentials. An unsigned StoreKit 1 receipt
  posted to an app that simply has no key yet therefore marks the app `failing` ("StoreKit 1
  receipts need …").
- A Play app without a service account answers 503 `7101`, which the SDK retries. It also marks the
  app failing. A Stripe or Galaxy app without a key answers 500 and is not marked.

Tests are mirrored on SQLite, each with its own seed in `tests/sqlite/`:

| Store | TypeScript suite | Rust test file | Tests |
|---|---|---|---:|
| App Store | `apple.test.ts` | `apple_receipts.rs` | 14 |
| Play Store | `google.test.ts`, the receipt describe and the receipt half of the upgrade case | `google_receipts.rs` | 11 |
| Stripe | `stripe.test.ts`, the receipt describe and the two re-post-after-refund cases | `stripe_receipts.rs` | 8 |
| Galaxy | `galaxy.test.ts`, the receipt describe | `galaxy_receipts.rs` | 4 |

`receipts.rs` now expects the App Store app to answer 400 `7103` for a Test Store token. A Roku app
keeps the 501 check. `fr-stores` gained 3 unit tests for the receipt parser.

Not ported:

- App Store:
  - `chainTransactionIds` (used only to adopt an imported chain).
  - The rule that keeps the stored plan and offer when an unsigned StoreKit 1 receipt is posted
    again: such a re-post clears them.
  - The JWT cache: a token is minted per call.
- Play:
  - `replacedOrderIds`.
  - The OAuth exchange is the deployment's `PlayTokenSource`. Its failure is 503 "Google OAuth
    failed", where the TypeScript calls a refused service-account key a credentials problem and
    marks the app.
- Stripe: a hint-only key (named in `secret_hints`, no value) answers the
  `assertStoreSecretsOpened` message.
- Amazon receipts still do not go through `withCredentialHealth`.

Gate (`/tmp/opencode/rd-target-receipts`), passed before each of the four commits:

- `cargo fmt --all --check`
- `cargo clippy --workspace --all-targets -D warnings`
- `cargo check --target wasm32-unknown-unknown` for fr-api-worker, fr-api, fr-db and fr-stores
- `cargo test -p fr-api -p fr-db -p fr-stores`, all passing, 0 failed:

| Commit | Tests passed |
|---|---:|
| App Store | 1,117 |
| Play | 1,128 |
| Stripe | 1,136 |
| Galaxy | 1,140 (1 ignored) |

## 3bx. Recorded events queue customer webhook deliveries (OPEN #16)

`services/events.ts` `queueDeliveries` is ported. Every `events` row the Rust API writes is now
queued to each enabled webhook of the project whose filters match, then (best-effort) to partner
integrations: `fr_db::webhooks::queue_event_deliveries` (webhook half: enabled, environment `both`
or the event's, the webhook's app if set, an empty filter or one naming the type, and the opt-in
types (SUBSCRIBER_ALIAS, funnel and paywall events) only when named; one pending row per webhook,
due now, `on conflict (webhook_id, event_id) do nothing`, a lower-case v4 id) and
`fr_api::event_queue::queue_deliveries` (both halves; a webhook insert error fails the request like
the TypeScript's `await`, an integration error is logged). The payload is not copied: the delivery
tick (`webhook_delivery`) sends the stored `{api_version, event}` and signs it per attempt, and the
post-response kick already wakes it after `/v1/receipts` and the notification routes.

Call sites: `receipts::record_event` (every lifecycle event of receipts and store notifications,
TRANSFER after a restore), the v2 transfer action's TRANSFER (`customer_actions`), the rewarded-ad
VIRTUAL_CURRENCY_TRANSACTION (`ads`), PURCHASE_REDEEMED (`web_checkout`), EXPERIMENT_ENROLLMENT
(`fr_db::experiments`, webhooks only) and SDK paywall events: `forwardPaywallEvents` is ported as
`fr_api::paywall_events` (only events with the SDK's own id, only when an enabled webhook or
integration names the type; an `events` row whose id is the SHA-256-derived v5 UUID of
`paywall-event:<project>:<sdk id>`, so a resent batch inserts and queues nothing; the webhook body
with the flattened `presented_offering_context`, the paywall's name, sdk/platform version and the
customer's attributes; errors never fail the batch).

Found and fixed on the way: `record_event` passed the upper-case environment (`SANDBOX`) to the
integration queue, so an integration limited to `sandbox` or `production` never matched and the
Cloud go-live gate (which tests `production`) never held; the queue now gets the column's lower-case
value. The v2 transfer action stored a flat TRANSFER payload instead of `recordEvent`'s
`{api_version, event}` (and kept `app_id` for the PROMOTIONAL store); it now stores the TypeScript
shape, so a webhook receives the same body.

Tests mirrored: `packages/contract/test/rest-webhooks.test.ts` "delivers the event with
Authorization and a valid HMAC signature", "filters by environment and event type" and the paused
webhook → `crates/fr-api/tests/event_webhooks.rs` (an INITIAL_PURCHASE through `POST /v1/receipts`
queues one delivery per matching webhook (no filter, `sandbox`, the app's own filter); production,
another app, RENEWAL-only, SUBSCRIBER_ALIAS-only and paused get none; a re-post queues nothing; the
delivery tick sends the stored payload with Authorization and a verifying signature; the restore's
TRANSFER is queued); `apps/server/test/paywall-events.test.ts` (both paywall tests) →
`tests/sdk_rest.rs` `paywall_events_reach_the_webhooks_and_integrations_that_opted_in`;
TRANSFER and VIRTUAL_CURRENCY_TRANSACTION queueing → assertions added to `tests/customer_actions.rs`
and `tests/ads.rs`.

Not ported: SUBSCRIBER_ALIAS is still not recorded (OPEN #25); EXPERIMENT_ENROLLMENT reaches
webhooks but not integrations; paywall forwarding runs before the answer (the TypeScript defers it).

Gate (`/tmp/opencode/rd-target-events`): `cargo fmt --all --check`, `cargo clippy --workspace
--all-targets -D warnings`, `cargo check --target wasm32-unknown-unknown` for fr-api-worker, fr-api
and fr-db, `cargo test -p fr-api -p fr-db -p fr-api-node -p fr-api-worker` **746 passed, 0 failed**.

## 3by. Non-USD prices convert to USD; hourly exchange-rate refresh (OPEN #17)

`services/fx.ts` `ratesOn`/`usdValue` are ported as `fr_db::fx::rates_on` and
`fr_db::fx::usd_value`: USD passes through, a zero amount is 0, otherwise the ECB rate of the
purchase date (cached in `fx_rates` within 4 days, else the nearest cached day before or after, else
the bundled table), then the currency-API rate for currencies the ECB does not publish (from
2024-03-02), rounded to 4 decimals; `None` only when no table knows the currency. The receipts
block's `usd_value` now calls it, so `transactions.price_usd`, `revenue_usd` and the webhook
`price` are filled for every currency (tests: a subscription in EUR 9.99 at 1.2 → 11.988; a Sunday one-time GBP 17 at
Friday's rate → 22; SAR 37.50 through the currency API → 10).

The ECB CSV and currency-API JSON parsers are ported (`fr_db::fx::parse_ecb_csv`,
`parse_usd_json`), and `fr_api::fx` fetches them through the existing `ExportTransport` seam (the
jsDelivr URL, then the pages.dev mirror; the ECB 14-day window). `run_fx_refresh_tick` saves both
sources once per hour and skips a source whose today's row is cached. It is called from the
Worker's `scheduled` handler and the Node delivery ticker (each in the first minute of the hour,
next to the other hourly jobs); tests use a fake transport.

Deviations, flagged: the TypeScript `usdValue` fetches a missing day on demand with `ctx.fetch`
inside the purchase; the Rust apply path has no HTTP seam, so it reads the cache and the bundled
tables only, and the refresh job keeps the cache current. The TypeScript scheduler (`tick.ts`)
has no FX job at all (rates are only fetched on demand or by `ensureEcbRange` for charts), so the
hourly refresh is new. Not ported: `ensureEcbRange` (charts backfill a range on demand) and
re-pricing rows recorded before this change.

Tests: `apps/server/test/fx.test.ts` (parsers, nearest-day and bundled fallbacks, the
currency-API first day, the mirror after a jsDelivr failure) → `crates/fr-api/tests/fx.rs`
(7 tests, including a receipt in EUR and GBP through `POST /v1/receipts` and the hourly skip).

Gate (`/tmp/opencode/rd-target-events`): `cargo fmt --all --check`, `cargo clippy --workspace
--all-targets -D warnings`, `cargo check --target wasm32-unknown-unknown` for fr-api-worker, fr-api
and fr-db, `cargo test -p fr-api -p fr-db -p fr-api-node -p fr-api-worker` **753 passed, 0 failed**.

## 3bz. Purchases credit their virtual currencies (OPEN #20)

`services/virtual-currencies.ts` `grantForPurchase` is ported as `fr_api::currency_grants` and called
where `purchases.ts` calls it: after the ledger row of a subscription purchase, renewal or trial
(`apply_subscription`) and of a one-time purchase (`apply_one_time`), so receipts and store
notifications both credit. For each active currency of the project (oldest first), the grants
whose products match the purchase (the app's products, matched by `product_keys_for` with the plan)
add `amount` (`trial_amount` for a trial); nothing is credited to a blocked customer, nor for a
sandbox purchase outside the project's sandbox-testing access (`project_access`/`access_for`). Each
credit goes through `fr_db::ads::adjust_currency` with source `purchase` and the store transaction
id as reference, so a re-posted receipt credits nothing. Each grant records one
VIRTUAL_CURRENCY_TRANSACTION in RevenueCat's field set (`adjustments` with the currency's code, name
and description, `product_display_name` falling back to the store identifier, `source:
"in_app_purchase"`, `purchase_environment`, `virtual_currency_transaction_id` `vatx…`), queued to
the webhooks and integrations like every recorded event (OPEN #16).

Tests: `packages/contract/test/v2-extras.test.ts` "in-app currencies" (the three purchase-grant
tests) and the currency halves of `apps/server/test/project-settings-tabs.test.ts` (sandbox testing
access, blocked customers) → `crates/fr-api/tests/currency_grants.rs`: two consumables and a subscription through
`POST /v1/receipts` credit 100 + 100 + 500, a re-post credits nothing, the SDK's
`/v1/subscribers/{id}/virtual_currencies` reads 700, three events with the exact key set are queued
to the webhook, an archived currency stops granting; a blocked customer and a sandbox purchase
outside the allowlist credit nothing, an allowlisted tester is credited.

Not ported: `expire_at_cycle_end` (the TypeScript stores it but no code path reads it either).

Gate (`/tmp/opencode/rd-target-events`): `cargo fmt --all --check`, `cargo clippy --workspace
--all-targets -D warnings`, `cargo check --target wasm32-unknown-unknown` for fr-api-worker, fr-api
and fr-db, `cargo test -p fr-api -p fr-db -p fr-api-node -p fr-api-worker` **755 passed, 0 failed**.

## 3ca. Store traffic adopts imported chains (OPEN #21)

`services/imported-chains.ts` `adoptImportedChain` is ported as `fr_api::imported_chains`
(`adopt_google`, `adopt_apple`, `fold`), with the TypeScript's four call sites:
- `applySubscription` (`receipts::apply_subscription`, with the customer as owner) and
  `applyFromStore` (`receipts::apply_from_store`, no owner), before the chain is read;
- the Play sync (`google_notifications::sync_subscription`): when Google returns the subscription
  and no row holds the token, its order ids (`latestOrderId`, the line item's
  `latestSuccessfulOrderId`) and, when the `linkedPurchaseToken` has no row either, the order ids
  Google reports for that replaced token (`replacedInfo(...).orderIds`, an invalid token giving
  none) adopt the `needs_token_refresh:<order>` rows; the row is then read again;
- the App Store notification route (`notifications::process`): an auto-renewable transaction adopts
  a row keyed by a guessed id (original id null) before the purchase is looked up, after the
  Refund Control actions as in the TypeScript.

The fold matches the TypeScript: the newest candidate becomes the chain under the real key (with
the earliest original purchase date and, for Apple, `original_transaction_id`), the others are
deleted; on D1 each step is its own statement in the same order, so a failed step is finished by
the next adoption. A row whose original id the store confirmed is never re-keyed.

Tests: `apps/server/test/import.test.ts` "a chain imported by order id before its purchase token
was known" (renewal notification, upgrade with `linkedPurchaseToken`) →
`crates/fr-api/tests/google_notifications.rs`
`a_renewal_notification_carrying_the_token_renews_the_imported_row` (one row, re-keyed `tok_real`,
RENEWAL only) and `an_upgrade_linked_to_an_imported_purchase_keys_the_old_row_and_ends_it` (old row
keyed `tok_old`, same customer, INITIAL_PURCHASE premium + PRODUCT_CHANGE pro); "a store
notification for the current transaction re-keys the chain instead of dropping it as unknown" and
"an original transaction id confirmed by the store is not re-keyed" →
`crates/fr-api/tests/apple_notifications.rs`
`a_notification_re_keys_an_imported_chain_split_after_a_lapse`; plus a unit test of `uniq` in
`imported_chains.rs`. The imported rows are seeded in the shape the v2 import writes.

Not ported: the device-post cases ("the device posting the token/current transaction…") need the
App Store and Play receipt verification, which `POST /v1/receipts` does not have yet (OPEN #15);
the adoption runs on that path already. `chainTransactionIds` from an Apple receipt's history and
the purchase's `replacedOrderIds` are not filled for the same reason (the Play notification path
reads the replaced order ids itself).

Gate (`/tmp/opencode/rd-target-events`): `cargo fmt --all --check`, `cargo clippy --workspace
--all-targets -D warnings`, `cargo check --target wasm32-unknown-unknown` for fr-api-worker, fr-api
and fr-db, `cargo test -p fr-api -p fr-db -p fr-api-node -p fr-api-worker` **759 passed, 0 failed**.

## 4. Visual parity harness

`tools/visual-parity` drives Playwright, logs in through `POST /auth/login`, hides motion and compares
PNG screenshots with pixelmatch at 1440×1000 and 390×844. Sanity run, React against itself:

```
[parity] PASS login     diff=0.0062%
[parity] PASS signup    diff=0.0062%
[parity] PASS overview  diff=0.0141%
[parity] PASS customers diff=0.0000%
[parity] PASS catalog   diff=0.0000%
[parity] PASS charts    diff=0.0000%
[parity] PASS settings  diff=0.0000%
7 passed, 0 failed
```

Threshold 0.1 % of pixels. React ↔ Leptos, same command with `--b http://localhost:8091`:

```
[parity] PASS login    1440x1000 diff=0.0000% (repeat 0.0062%)
[parity] PASS signup   1440x1000 diff=0.0000%
[parity] PASS overview 1440x1000 diff=0.0000% (repeat 0.0475 %, 0.0499 % — Setup-health live clock)
[parity] PASS login     390x844  diff=0.0000%
[parity] PASS signup    390x844  diff=0.0270%
[parity] PASS overview  390x844  diff=0.0000%
[parity] PASS customers 1440x1000 diff=0.0006%  (8 px)
[parity] PASS customer-detail 1440x1000 diff=0.0035%  (support_vip_1)
[parity] PASS customers  390x844  diff=0.0000%
[parity] PASS catalog-offerings    1440x1000 diff=0.0000%
[parity] PASS catalog-products     1440x1000 diff=0.0000%
[parity] PASS catalog-entitlements 1440x1000 diff=0.0000%
[parity] PASS catalog-offerings     390x844  diff=0.0000%
[parity] PASS catalog-products      390x844  diff=0.0000%
[parity] PASS catalog-entitlements  390x844  diff=0.0000%
[parity] PASS charts (revenue, mrr, cohort) 1440x1000 diff=0.0000 %
[parity] PASS charts (revenue, mrr, cohort)  390x844 diff=0.0000 %
[parity] PASS paywalls            1440x1000 / 390x844 diff=0.0000 %
[parity] PASS paywall-templates   1440x1000 diff=0.0106 %
[parity] PASS webhooks (list)     1440x1000 / 390x844 diff=0.0000 %
[parity] PASS webhook detail     1440x1000 diff=0.0160 % (relative "2m ago" only)
[parity] PASS settings tabs: audit 0.0000 %, collaborators 0.0026 %, verified 0.0121 %,
               domains 0.0162 %, export 0.0000 %, ai 0.0028 %, benchmarks 0.0000 %
```

`/login`, `/signup` and the full Overview (ask bar, growth insights, recent transactions, setup
health) are pixel-identical or within 0.05 % at both viewports. The only residual is React re-rendering
the Setup-health "Last received … ago" text every second; there is no layout or content shift.

## 5. Rust Worker on Cloudflare

`crates/fr-api-worker`: `#[event(fetch)]` calls the same `fr-api` axum router; `/db` opens Hyperdrive
through `worker::Socket` + `tokio-postgres`.

```
wasm raw   1 068 648 bytes (1.02 MiB)
wasm gzip    398 360 bytes (389.0 KiB)   # 6.3 % of the 6 MB budget
local curl  /            200 {"docs":"https://github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs.md","name":"FullRevenue"}
local curl  /healthz     200 {"ok":true}
local curl  /readyz      200 {"ok":true}
local curl  /nope        404
local curl  /db          503 (no Postgres at the local binding, transport reached)
```

No deployment was made and no Cloudflare account or real secret was touched.

## Reproduction prerequisites

- Rust 1.95, `wasm32-unknown-unknown`, `trunk`, docker, Node 24, pnpm (installed).
- `pnpm install --frozen-lockfile` at the repo root.
- `pnpm --filter @revenuedot/dashboard build` once for the React baseline.

## Known gaps at this commit

- Only `/`, `/healthz`, `/readyz`, `/v1/health`, `/v1/health/connectivity` and
  `/v1/subscribers/{id}` are ported: **5 of 950 route registrations**.
- Customer info omits `access` (blocked customers, sandbox testing), `management_url` from recovery
  cases, SDK version recording, subscriber tokens, and `X-Platform` app selection.
- The dashboard Leptos app is the next block; React is still the reference for the pixel gate.
- The Worker `/db` 200 path and p95 need a reachable Hyperdrive database; transport is proven to
  connect, not to complete `SELECT 1`.