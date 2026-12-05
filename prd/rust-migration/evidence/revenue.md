# Evidence: area `revenue` (OPEN.md rows 23, 25, 15, 24, 2)

Branch `t3/port-revenue-and-misc-features`. Reference: `apps/server/src`, `packages/core/src`,
`ee/server`. No schema change was needed (no `0003_*.sql`): every table the ports write already
exists in `packages/db/migrations-sqlite/0000_init.sql` / `0001_ee.sql`.

Commits:
- `93054e35` Port the purchase pipeline's revenue details (row 23, row 25 event details)
- `b68252cb` Verify Roku receipts and mark refused Amazon and Play credentials (row 15)
- `9e3bd215` Port the Roku Pay push route (row 15)
- `16269754` Send payment recovery emails from the app, in its layout (row 25 mail layout, row 2 headers)
- the final commit of this report (everything below that is not in the four above)

## Row 23: closed (earlier commit `93054e35`)

See that commit: revenue details of the purchase pipeline, with its tests.

## Row 15: closed (earlier commits `b68252cb`, `9e3bd215`)

Roku receipt verification, Roku Pay push route, refused Amazon/Play credentials marked failing.

## Row 24: partially closed

| Item | Status | Where |
|---|---|---|
| Stripe writes: discount coupons and promotion codes | ported | `crates/fr-api/src/stripe_writes.rs:331` (`syncCoupons`), `:386` (`syncCodes`), `:486` (`setCodesActive`), `:515` (`deleteCoupons`); routes in `crates/fr-api/src/discounts.rs` follow `routes/v2/discounts.ts` (create → sync, failure deletes the row; patch, delete, toggle, codes create/delete) |
| Stripe writes: web products | ported | `crates/fr-api/src/web.rs:1514`: reads `/v1/prices/{id}` or creates the product (`rd-product-{id}`) and price (`rd-price-{id}`) with idempotency keys, the recurring/type/amount checks and the 409 for a price already used in the app |
| Stripe writes: checkout coupons | ported | `crates/fr-api/src/web_checkout.rs:164`: a missing coupon or promotion code is synced before checkout (a failed sync is logged, then the missing coupon refuses as in the TS) |
| Stripe transport | `post` / `delete` / `get_path` | `crates/fr-api/src/stripe_client.rs:182` |
| `customer_attribution` rebuild | ported | `crates/fr-db/src/customers.rs:2558` (`syncAttribution` of one customer), `:2578` (after a write of attribution keys); called from the SDK attributes routes, receipts attributes, Stripe notifications, customer actions and `merge_customers` (`crates/fr-db/src/models.rs:428`) |
| AdServices token resolution | ported | `crates/fr-api/src/adservices.rs:102` (after the answer, `Deferred`), `:140` (4 attempts, 5 s apart, retry on 404/5xx/network), set once then rebuild; wired in `receipts.rs:146` and the `adservices_attribution` route |
| Customer Center ticket email | ported | `crates/fr-api/src/sdk_rest.rs:647`/`:785`: `supportTicketEmail` in the app's layout (`billing::layout`), reply-to the customer, `emailed = true` after the send |
| Paywall / funnel AI | **not ported** | `paywalls_write.rs:2224`, `funnels.rs:1629` still answer the TS generic 502 after every check and rate limit; with no model configured the answer is the 503 "No language model is configured" (already in place). Left: the model transport (Workers AI binding `AI`, AI Gateway / OpenAI / Anthropic over HTTP; `fr-assistant` has a reusable provider transport) and the designer (`packages/core/src/paywalls/designer/*`, `funnels/ai.ts`, `services/paywall-ai.ts`, about 1,300 lines). `repairPaywall`, which the designer ends with, is now ported (row 25). |

Tests: `adservices.rs` unit test (`adServicesToAttributes`); web_billing integration tests updated
for the Stripe writes (see "Tests" below).

## Row 25: partially closed

| Item | Status | Where |
|---|---|---|
| `experiments`/`renewal_number`, SUBSCRIBER_ALIAS, EXPERIMENT_ENROLLMENT to integrations, paywall events after the answer, Play/Paddle `resume_at` → SUBSCRIPTION_PAUSED | ported | commit `93054e35` |
| import `emit_events` | ported (no more 500) | `crates/fr-api/src/import_v2.rs:950`: each imported customer goes through the purchase pipeline (`apply_purchases`), so the events and deliveries are the live ones; the transactions are then marked `source = 'import'` |
| Amazon / Roku / Galaxy credential checks | ported | `crates/fr-api/src/apps_setup.rs:695`, `:738`, `:767` (probe calls, TS messages); `fr-stores/src/galaxy/api.rs` `fresh_access_token` |
| paywall `repair` | ported | `crates/fr-paywalls/src/repair.rs:2031` (`repairPaywall`), `POST …/paywalls/validate` with `repair: true` answers `fixes` and the repaired document (`paywalls_write.rs`) |
| background customer counts | **not ported** | Counts still run in the request for every project (exact, unbounded for large projects). Left: `services/customer-counts.ts` (`exactCount` with the 5,000 inline limit, the `customer_counts` rows, `runCountJobs` in the tick with cursor + partial accumulators for the four counters: customer list, audience, refund policies, win-back). The table exists; the four Rust counters are full scans that must become incremental accumulators first. |
| dashboard `current_offering` targeting | ported | `crates/fr-api/src/customers.rs:2214`: override, then running experiment, then the first live targeting rule (nothing enrolled), then the default |
| SaaS certificate for the verified-metrics domain | ported | `crates/fr-api/src/settings.rs:1988` + `crates/fr-db/src/settings.rs:937`: custom hostname created (or re-created on 404) through the Cloudflare gateway when verified, dropped when the domain changes or verification fails; the document reports the certificate status |
| audit retention tick | ported | `crates/fr-api/src/ee.rs:448` (`enterpriseTick`): expired SSO requests / SAML assertions, hourly `purgeAuditLogs`, and on Cloud `purgeCloudAuditLogs` (`crates/fr-db/src/settings.rs:1370`) with `orgsWithPlans`; due again on the next tick when rows are left. Tick change kept minimal: one call in the Worker cron (`crates/fr-api-worker/src/lib.rs:545`) and one in the self-hosted archive tick (`crates/fr-api-node/src/gateways.rs:764`) |
| delivery time budgets | ported | `crates/fr-api/src/webhook_delivery.rs:492` (20 s per run, measured from the transport's attempt times; no new claims once spent) |
| public-page edge cache | already present | `crates/fr-api/src/public_pages.rs:118` (`caches.default` on Workers); the stale module note was corrected |
| Retention Messaging upload | ported | `crates/fr-api/src/lifecycle.rs:1196` (`syncMessaging`): Upload Message (409 = already there), default messages, real-time URL, errors per item, saved config |
| recovery mail layout | ported | commit `16269754` (`lifecycle.rs:2053` `app_email`) |
| funnel analytics fan-out | ported | `crates/fr-api/src/funnel_events.rs:187` (`recordFunnelEvent`: UTM/click ids, GPC, landing context, FUNNEL_* event queued to webhooks and integrations); called from `pay.rs:1165`, `web_checkout.rs:633`, `stripe_notifications.rs:1236` |

## Row 2: partially closed

- Payment-recovery mail headers: done (commit `16269754`).
- Onboarding-journey sender: **blocked**. The TS sends from `JOURNEY_FROM` ("RevenueDot
  <hello@mail.revenuedot.app>"), Cloud only. FullRevenue has no sender identity and no verified
  sending domain for these mails yet (owner decision + a mail domain). The port also needs IANA
  time zones (send at the user's local hour: `chrono-tz` costs Worker size) and a tick job (the
  tick belongs to another agent). About 950 TS lines, 540 of them copy.

## Tests

Ported TS cases only:
- `crates/fr-paywalls/src/repair.rs` tests: the three `repairPaywall` cases of
  `packages/core/test/paywalls.test.ts` (missing packages and purchase button, a valid template
  keeps its texts, the sloppy model answer) plus the countdown date round trip.
- `crates/fr-api/src/adservices.rs`: `adServicesToAttributes`.
- `crates/fr-api/src/funnel_events.rs`: the UTM / click id reader.
- Integration tests that pinned the old gaps were updated: `tests/product_edits.rs` (validate with
  `repair`), `tests/web_billing.rs` (Stripe writes), `tests/webhook_delivery.rs` (options),
  `tests/sqlite_identify.rs` (`merge_customers` time).

## Gates (run once at the end, after `cargo clean`)

- `cargo fmt --all --check`: ok.
- `cargo clippy -j 8 --workspace --all-targets -- -D warnings`: ok (after two fixes: a
  `nonminimal_bool` in `settings.rs`, a `type_complexity` in `import_v2.rs`, and an unused test
  helper).
- `cargo test -j 8 --workspace --no-fail-fast`: 1,929 passed, 3 failed, 2 ignored on the first run.
  The 3 failures were expectations that pinned the old gaps (`customers`, `sdk_rest`,
  `web_billing`); after updating them, those suites pass (`customers` 1, `sdk_rest` 6,
  `web_billing` 1, `product_edits` 1). The rest of the workspace was not re-run after those
  test-only edits; counted together: 1,932 passed, 0 failed, 2 ignored.
- `cargo check -p fr-api-worker -p fr-api -p fr-db --target wasm32-unknown-unknown`: ok.
- `worker-build --release`: ok. **Worker wasm gzip: 8,608,240 bytes, over the 6,291,456 budget.**
  This predates this pass: the same build of the commit before it (`16269754`) is 8,448,464 bytes,
  so this pass adds 159,776 bytes (+1.9 %). The local machine has no `wasm-opt`, and the output
  lands in `build/index_bg.wasm` (the `build/worker/*.wasm` glob in the brief matches nothing;
  CI's `find … -name '*.wasm'` finds it). Whoever owns the budget should check CI's number with
  `wasm-opt` and consider `opt-level = "z"` for the Worker profile.

## Notes for later agents

- The Rust tick has no payment-recovery runner and no customer-count runner; both are tick jobs.
- `stripe_writes.rs` needs a Stripe gateway on the state; without one a write answers the TS 422
  `store_error` "Stripe could not be reached" with `retryable: true` (no receipt path calls it, so
  the 5xx rule for `POST /v1/receipts` is untouched).
- A Stripe Connect app whose sealed account id cannot be opened (no store-secret key on the state)
  has no key: web products answer the 422 "no Stripe Connect platform key for the connection's mode".
- Test fixture fix: `tests/sdk_rest.rs` stored `ownership_type = 'purchased'`; the column holds the
  wire value `PURCHASED`, and the ticket path now scans the customer, which decodes it strictly.
- `customer_summaries.current_offering` now follows `currentOfferingFor`: the `tests/customers.rs`
  expectations changed from `default` to the running experiment (`exp_001`, variants b and a).
- A Customer Center ticket with `customer_details: {}` (explicitly empty) falls back to the default
  fields.
- The delivery budget is measured from the transport's reported times (no wall clock in the shared
  crate).
- A promotional import with `emit_events` uses only the first entitlement key.
- The data-exports commission belongs to row 3 (another agent).
- `repair_paywall` walks sorted JSON keys (serde_json has no `preserve_order`): "the first package"
  differs from the TS only for a package inside a stack badge.
