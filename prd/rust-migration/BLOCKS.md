# Migration blocks — what is done, what is next

Companion to `STATUS.md` and `EVIDENCE.md`. A block is one agent-sized unit with a test gate; the
order is the dependency order, not the order of the old repository.

## Done

| Block | Result | Gate |
|---|---|---|
| S1/S4 Worker spike | axum router on Workers, Hyperdrive via `worker::Socket` | 389 KiB gzip, local 200s |
| Core primitives | types, dates, ids, commissions, tax, entitlements, customer-info | 74 tests, clippy |
| Events + StoreKit | event derivation, `.storekit` parser | 8 000 differential cases = 0 gap |
| DB migrator | 46 migrations, 116 tables, Drizzle journal | docker Postgres, idempotent |
| SDK slice 1 | `GET /v1/subscribers/{id}`, health | differential 4/4 vs TS |
| Leptos shell | login, signup, sidebar, overview | **0.0000 %** login/signup, 1440 + 390 |
| Visual harness | Playwright + pixelmatch, 2 base URLs | TS vs TS 7 routes 0 fail |
| HTTP differential | cookie + SDK key, corpus, tags | 11 + 4 requests |
| Charts (in progress) | pure chart engine | agent |
| Offerings (in progress) | offerings + mapping | agent |

## Next blocks (ordered)

### SDK surface (product contract)

| Block | Routes / files | Depends on |
|---|---|---|
| SDK auth | `POST /v1/subscribers/identify`, `/alias`, `logOut`; `services/identity/*` | mergeCustomers |
| Test Store receipts | `POST /v1/receipts` (Test Store), receipt pipeline | events, stores/test_store |
| Attributes | `POST /v1/subscribers/{id}/attributes`, `/v1/customer/attributes` | models |
| Offerings targeting | `/v1/subscribers/{id}/offerings` with placements/targeting | offerings block |
| Paywalls + remote config | `/v1/subscribers/{id}/offerings` paywall JSON, remote config | fr-paywalls |
| Virtual currencies | balances, spend, grant | currency ledger |
| Customer Center | config, support ticket, refund request | support tables |
| Auth (token login) | `/v1/auth/*`, `/auth/login|token|revoke`, JWKS | identity |
| Apple ingestion | ASN v2 JWS verify, StoreKit 2 JWS, App Store Server API | fr-stores/apple |
| Google ingestion | Play Developer API, Pub/Sub OIDC, voided purchases | fr-stores/google |

### REST API (v1 then v2)

| Block | Scope |
|---|---|
| v1 | the 15 endpoints in `routes/rest-v1.ts` |
| v2 catalog | projects, apps, products, entitlements, offerings, packages |
| v2 customers | list, search, detail, attributes, aliases, transactions |
| v2 charts | metric endpoints + saved charts + rollups |
| v2 webhooks | endpoints, deliveries, retry, replay |
| v2 web billing | Stripe apps, configs, domains, discounts, purchase links, funnels |
| v2 lifecycle | experiments, targeting, audiences, win-back, recovery, refund control |
| v2 account/team | users, sessions, 2FA, OAuth tokens, members, roles, audit |
| v2 imports/exports | StoreKit/CSV import, archives, moves |

### Dashboard (Leptos), page by page

Overview → Customers (list + detail) → Catalog → Charts → Paywalls → Settings → Auth → Web →
Lifecycle → Experiments → Targeting → Ads → AI → Account. Each page: route, data hooks, same DOM and
classes as React, Playwright visual gate at 1440×1000 and 390×844.

### Long tail

- Site + docs: Zola (blocked locally until `../docs` is cloned; the Astro build needs it).
- `ee/`: organizations, custom roles, OIDC, SAML (`samael` spike), SCIM, retention, exports.
- CLI: `fullrevenue-cli import/export/move/admin` in Rust.
- MCP server: `rmcp`.
- Stores: Paddle, Amazon, Roku, Galaxy.
- Integrations: 39 partners (payload builders already in core; delivery queue).
- Cutover: shadow, canary, per-project flag, decommission.

## Rules for every block

1. Port the TypeScript behaviour, not the TypeScript structure; keep the wire bytes.
2. Add the ported tests, then a differential or fixture test, before claiming done.
3. `scripts/rust/check.sh` must pass; the visual harness must stay at 0 % for ported pages.
4. One writer per database; never point a test at Railway.
5. No `unsafe`, no clock/I/O in `fr-core`, no `unsafe` shortcuts around auth or signatures.