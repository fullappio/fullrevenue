# Evidence: ticks (OPEN.md rows 22, 26, 13, native incremental migrations)

Branch `t3/rust-tick-jobs-rollups`. The TypeScript reference is `apps/server/src/services/tick.ts`
and the services it calls. Every job runs from the minute cron in both adapters, as in the
TypeScript: `crates/fr-api-worker` (`scheduled`) and the native tick loop each call
`fr_api::tick::run_store_tick` before the delivery tick, `run_maintenance_tick` after it, and
`run_rollup_tick` last. Each job is fenced: an error goes into the report's `errors` (the adapter
logs it) and the next job still runs. Store and partner calls go through the existing seams
(`AppleGateway`, `PlayGateway` + `PlayTokenSource`, `Mailer`, the AdMob and App Store Connect
transports). The tests make no live calls.

## Row 22: every TypeScript tick job: closed

| Job (TypeScript) | Rust | Cadence and guards | Tests |
|---|---|---|---|
| EXPIRATION (`recordDueExpirations`) | `tick.rs` `run_store_tick` → `fr_db` expirations | every run, 500 at most | `tick/tests.rs` |
| Google Play voided purchases (`scanDueVoidedPurchases`) | `tick/voided.rs` | each app once a day; on failure, a credential failure is recorded and the scan retries in an hour | `tick/store_tests.rs` (3 cases) |
| Refund Control (`handleConsumptionRequest`, `retryDueConsumption`, refund outcomes) | `refunds.rs:546` (CONSUMPTION_REQUEST answer, V1 and V2 bodies), `refunds.rs:886` (retries), `refunds.rs:1001`/`1021` (REFUND and REFUND_DECLINED outcomes); `fr-db/src/refund_control.rs`; wired in `notifications.rs` and `receipts.rs` | every run, 20 at most, with backoff inside Apple's 12-hour window; Apple's final refusals stop the retries | `refunds_tests.rs` (8 cases) |
| Apple forward retries (#167) | `tick/forwards.rs` | every run from the Worker cron only (as in the TypeScript) | `tick/tests.rs` |
| Credentials re-check (`recheckDueCredentials`) | `tick/credentials.rs` | failing apps hourly, the others daily, 10 per run | `tick/store_tests.rs` |
| Store prices (`refreshDueStorePrices`) | `tick/store_prices.rs`, `fr-db/src/catalog_v2.rs` (`apps_due_price_refresh`, `claim_price_refresh`) | each app once a day, 5 apps and 20 s per run, claimed before it is read | the refresh itself is tested with `store_products`; the daily selection has no test of its own |
| Alert emails (`runAlerts`) | `alerts.rs:71`, `fr-db/src/alerts.rs`; the webhook TEST probe is `webhooks_write.rs:770` `queue_test_delivery` (shared with "Send test") | every run; one email when an alert opens, at most one reminder a day, one when it resolves; claims are conditional writes | `tick/outreach_tests.rs` (open, remind, probe, resolve; integration failure rate) |
| Win-back campaigns (`runDueCampaigns`, `runCampaign`) | `lifecycle.rs:3247`, `lifecycle.rs:3342` | each campaign once a day at its UTC hour, 100 emails and 5 campaigns per tick, 500 per campaign a day, 2,000 per project a day | `tick/outreach_tests.rs`, `lifecycle_tests.rs` (run now) |
| Payment recovery (`runPaymentRecovery`, `sendDueStep`, `trackRecovery`) | `lifecycle.rs:2239`, `lifecycle.rs:2313`, `outreach.rs:172` (case tracking from the purchase pipeline, `receipts.rs`) | every run, 100 emails per tick, 2,000 per project a day; windows close first; the latest due step is sent and earlier unsent steps are skipped | `tick/outreach_tests.rs`, `lifecycle_tests.rs` (run now) |
| AdMob ad units (`refreshDueAdMob`) | `ads.rs:1345` | each connection once a day, 5 per run | the sync itself is tested in `tests/ads.rs`; the daily selection has no test of its own |
| Pruning (`pruneRejected`, `pruneRateLimits`, `pruneStreams`) | `tick/pruning.rs` | hourly at minute 7, once per process | `tick/tests.rs` |
| Funnel visitors' IP and user agent (`purgeFunnelClientContext`) | `tick/pruning.rs` | hourly at minute 7 | `tick/tests.rs` |

The win-back and recovery emails now use the TypeScript templates (`outreach.rs`, ported from
`mail/templates.ts`): the offer or update button through the click link, the open pixel when the
campaign tracks opens, the unsubscribe link with one-click headers, and the reply-to from the
project's support address. Before, the "Run now" handlers sent a plain email with no button. Both
"Run now" routes and both "Send test" routes use the same code as the tick.

Left for later (not in the TypeScript tick, or blocked):
- The Stripe fallback of the recovery `emailFor` (read the Stripe customer's email when the
  customer has no `$email`) is not ported: such cases are skipped with `no_email`.
- Account notification emails (weekly summary, experiment results, anomalies) and the customer
  count jobs belong to other areas and are not part of this row.
- `moves.rs` still uses `Instant` on wasm (not touched here).

## Row 26: revenuedot #146 and #167: closed
Ported in commit `f5de5ae0`: batched chart rollups with the Play $1M tier crossings computed once
per environment (`tick/rollups.rs`, `fr-core/src/commission.rs` `play_tier_crossings`) and Apple
forward retries (`tick/forwards.rs`). Tests in `tick/tests.rs`.

## Native incremental migrations: closed
Commit `b06aa1c7`: the native binary applies every `packages/db/migrations-sqlite/*.sql` file once,
tracked in `d1_migrations` like D1. A new migration is one line in `MIGRATIONS`
(`crates/fr-db/src/migrations_sqlite.rs`). Schema file added: `0002` (batched rollups).

## Row 13: the D1 10 GB cap: accepted as an operational limit
Documented in `docs/d1-size-limit.md`: what grows, how to watch the size (act at 7 GB), what the
tick already prunes, and the split by project id (a directory of project → data database, routing
in `state_for`, ticks per database, moves through the project move machine). Not built.

## Gates (final run, 2026-12-05)
- `cargo fmt --all --check`: clean.
- `cargo clippy -j 8 --workspace --all-targets -- -D warnings`: clean.
- `cargo test -j 8 --workspace --no-fail-fast`: 1,937 passed, 0 failed, 2 ignored. This area adds
  `refunds_tests.rs` (8), `tick/store_tests.rs` (4), `tick/outreach_tests.rs` (5), the template test
  in `outreach.rs`, and the earlier `tick/tests.rs` cases.
- `cargo check -p fr-api-worker -p fr-api -p fr-db --target wasm32-unknown-unknown`: clean. The App
  Store client keeps its token cache in an `Rc` on wasm, so the Refund Control call runs through
  `worker::send::SendFuture` (`refunds.rs`, `call_apple`), like the other wasm seams.
- `worker-build --release` (0.9.0, wasm-opt ran): `build/index_bg.wasm` is 25,179,055 bytes raw and
  **8,825,648 bytes gzip, over the 6,291,456 budget**. This was already the case before this branch:
  the same build of `3c4d3d94` gives 23,918,752 raw / 8,398,826 gzip. This branch adds about
  427 KB gzip. The overage comes from earlier work and needs its own fix (the CI job
  `Workers wasm build and size budget` fails on it). It is not addressed here.

## Notes for later agents
- The migration runner falls back to "run the file, then record it" when the client refuses
  interactive transactions (D1 mode). Before, `tests/sqlite_analytics.rs` failed on it
  (`crates/fr-db/src/migrations_sqlite.rs`).
- Migration numbers 0003 and 0004 are left for the other areas. This area added only 0002.
- Currency conversion in Refund Control uses stored FX rates only (no fetch in the tick).
- Kicked (request-triggered) runs do deliveries only; every job above runs from the cron.
