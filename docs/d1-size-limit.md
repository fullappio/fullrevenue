# The D1 size limit and splitting an instance by project

**Status (2026-12-04): accepted as an operational limit, not built.** An instance runs on one D1
database (`DB` in `crates/fr-api-worker/wrangler.toml`), and Cloudflare caps one D1 database at
10 GB on the Workers Paid plan (500 MB on Free;
[D1 limits](https://developers.cloudflare.com/d1/platform/limits/)). Both instances are far from it
today. This page says what fills the database, how to watch it, what the server already prunes, and
how a large installation splits by project when it gets close. Self-hosted servers on one SQLite
file have no such cap (`crates/fr-db`, native build).

## What grows
Rows per project grow with traffic. The largest tables, roughly in order:

| Table | Grows with | Kept |
|---|---|---|
| `events`, `webhook_deliveries`, `integration_deliveries` | every purchase event, times the number of webhooks and integrations | events forever; delivery attempt details are trimmed by the tick (`pruneAttemptLogs`) |
| `store_notifications` | every App Store, Google Play, Amazon and Stripe notification | rejected requests are pruned hourly after 7 days (`tick/pruning.rs`) |
| `transactions`, `subscriptions`, `non_subscriptions` | purchases | forever (they are the customer's history) |
| `customers`, `customer_aliases`, `customer_attributes` | installs | forever, until the developer deletes a customer |
| `funnel_*`, `paywall_events` | web funnel and paywall traffic | visitors' IP and user agent are purged hourly (`tick/pruning.rs`) |
| `chart_*` rollups | days times projects | rebuilt from the rows above (`tick/rollups.rs`) |

## Watching the size
- `npx wrangler d1 info fullrevenue` (per Cloudflare account) prints the database size.
- Act at **7 GB**: that leaves time to plan a split while writes keep working. D1 refuses writes once
  the database is full, and `POST /v1/receipts` would then answer 5xx (temporary failure, so the
  SDKs retry) for every app on the instance.

## The split: one D1 database per group of projects
Every row that matters belongs to one project (`project_id` on every tenant table), and every request
names its project before it touches tenant data: SDK calls through the public API key (key → app →
project), store notifications through the app id in their URL, API v2 and dashboard calls through
the project id in their path. That is what makes a split by project id possible:

1. **A directory.** A small D1 database (or the instance's existing `DB`, kept for accounts, users,
   organizations and API keys) maps each project id to the binding of its data database
   (`DB_1`, `DB_2`, ...). New projects go to the database with the most room.
2. **Routing.** `state_for` in `crates/fr-api-worker` resolves the project first, then hands
   `fr_db` the client of that project's database. Cross-project reads (the account overview, the
   admin pages, benchmarks) query each data database and merge the results.
3. **Ticks.** The minute cron runs each job once per data database, with the same guards; the
   claims in each job already make overlapping runs safe.
4. **Moving a project between databases** reuses the project move machine (`crates/fr-api/src/moves.rs`:
   export, copy, verify counts and checksums, pause, copy again, go live, forward), with the target
   being another database of the same instance instead of another server.

Splitting is a code change in `crates/fr-api-worker` and `crates/fr-db` (connection by project),
not a schema change: every table keeps its shape. It is tracked as row 13 of
`prd/rust-migration/OPEN.md` and is built when an instance reaches the 7 GB mark, or before a
customer is expected to bring more than a few GB on their own.
