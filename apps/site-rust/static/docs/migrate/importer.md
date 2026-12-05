---
title: "How do I import a RevenueCat project with the fullrevenue CLI?"
description: "fullrevenue-cli import copies apps, SDK keys, catalog, customers, subscriptions and purchases from RevenueCat's API v2 into FullRevenue. It resumes after a stop and is safe to run again."
url: https://up.vocostar.com/docs/migrate/importer
---

# How do I import a RevenueCat project with the fullrevenue CLI?

Run `fullrevenue-cli import --from-revenuecat` in a terminal: it asks for a RevenueCat v2 secret key and a FullRevenue secret key, and hides what you type. It reads your RevenueCat project through RevenueCat's REST API v2 and writes it into FullRevenue: apps, public SDK keys, products, entitlements, offerings, packages, customers, aliases, attributes, subscriptions and one-time purchases. It sends no webhooks, resumes where it stopped, and a second run changes nothing that is already right.

**The CLI is `fullrevenue-cli`, built from [`crates/fr-cli`](https://github.com/fullappio/fullrevenue/tree/main/crates/fr-cli)** (`cargo install --path crates/fr-cli`); it is not published to a registry, and its RevenueCat import is still being ported from the TypeScript CLI.

## Run it
```bash
fullrevenue-cli import --from-revenuecat --rc-project proj... --to https://fullrevenue.example.com
```

It asks for the two secret keys it needs. Nothing you type or paste is shown, and the keys never go in a command, so they stay out of your shell history:
```text
RevenueCat secret API key (v2, sk_...):
FullRevenue secret API key for the target project:
```

From source instead (needs pnpm):
```bash
git clone https://github.com/fullappio/fullrevenue && cd fullrevenue && pnpm install
pnpm --filter fullrevenue cli import --from-revenuecat --rc-project proj... --to https://fullrevenue.example.com
```

You need:
1. **A RevenueCat secret API key, version 2**, with read access to project configuration (apps, products, entitlements, offerings, packages) and customer information (customers, subscriptions, purchases). A RevenueCat OAuth token (`atk_...`) also works. A public SDK key does not.
2. **Your RevenueCat project id** (`proj...`). It is in the RevenueCat dashboard URL.
3. **A running FullRevenue server and a secret key** (`sk_...`) for the project you import into. Create one on the dashboard's **API keys** page. See [Which key goes where](https://up.vocostar.com/docs/concepts/projects-and-apps.md#which-key-goes-where).

## Commands
| Command | What it does | Needs |
|---|---|---|
| `fullrevenue-cli import --from-revenuecat` | Imports the catalog, then customers page by page | `--rc-project`, `--to`; asks for both keys |
| `fullrevenue-cli import verify` | Compares every customer's active entitlements between RevenueCat and FullRevenue | `--rc-project`, `--to`; asks for both keys |
| `fullrevenue-cli import plan` | Prints the cutover steps with your app ids and URLs filled in | `--to` (`--rc-project` optional); asks for the FullRevenue key |

## Flags
| Flag | Meaning | Default |
|---|---|---|
| `--rc-project <id>` | RevenueCat project id | `REVENUECAT_PROJECT_ID` |
| `--to <url>` | Your FullRevenue server, e.g. `http://localhost:8787` | `FULLREVENUE_URL` |
| `--to-project <id>` | FullRevenue project id | the key's project |
| `--state <file>` | State file for resuming | `./fullrevenue-import-<rc project>.json` |
| `--dry-run` | Read everything and report what would change; write nothing | off |
| `--restart` | Ignore the state file and start from the first customer | off |
| `--concurrency <n>` | Customers fetched in parallel | 4 |
| `--limit <n>` | Import only the first n customers, for a trial run | all |
| `--page-size <n>` | Customers per page and per import call, at most 100 | 50 |
| `--google-tokens <csv>` | Google Play purchase tokens you already have | none |
| `--no-public-keys` | Keep FullRevenue's own SDK keys instead of copying RevenueCat's | off (keys are copied) |
| `--emit-events` | Record lifecycle events and send webhooks for imported purchases | off |
| `--json` | Print the report as JSON | off |
| `-h`, `--help` | Show help | |

One more flag exists for testing and is not in `--help`: `--rc-url <url>` (RevenueCat's API base, default `https://api.revenuecat.com`). `--from-revenuecat` names the source; it is accepted but not required.

**A page that times out.** The CLI waits 60 seconds for each import call and tries a page that timed out once more. If it times out again, the import stops with a message such as `Run the same command again with --page-size 25: it resumes at this page.` Run that command: the state file keeps every page already imported, and pages are idempotent. Versions before 0.3.0 read pages of 100 and retried a timed-out page five times.

**Keys.** In a terminal, the CLI asks for each missing key with hidden input. It accepts a RevenueCat secret key (`sk_...`) or OAuth token (`atk_...`) and asks again when you paste a public SDK key. Without a terminal (CI, piped input), nothing can be typed, so set the keys from your secret store:

| Variable | Key | Flag (also works) |
|---|---|---|
| `REVENUECAT_API_KEY` | RevenueCat secret key, v2 (`sk_...`) or OAuth token (`atk_...`) | `--rc-key <key>` |
| `FULLREVENUE_API_KEY` | FullRevenue secret key of the target project | `--to-key <key>` |

A key passed as `--rc-key` or `--to-key` stays in your shell history, so prefer the prompt or the variable. A flag wins over its variable, and either one skips the prompt. `REVENUECAT_PROJECT_ID` and `FULLREVENUE_URL` work the same way for `--rc-project` and `--to`.

**Exit codes:** `0` success; `1` failure, or differences found by `import verify`; `2` wrong usage, such as a missing flag, a missing key without a terminal, or a public key passed as `--rc-key`; `130` cancelled with Ctrl+C at a key prompt.

Source: [`packages/importer/src/cli.ts`](https://github.com/fullappio/fullrevenue/blob/main/packages/importer/src/cli.ts).

## Start with a dry run
```bash
fullrevenue-cli import --from-revenuecat --rc-project proj... --to http://localhost:8787 --dry-run
```
A dry run reads the whole RevenueCat project and prints what it would create. It writes nothing to FullRevenue and does not save a state file. Add `--limit 50` to try the real import on 50 customers first.

## Stop and resume at any time
- Progress shows on one line on stderr. The report goes to stdout.
- The state file (`fullrevenue-import-<rc project>.json` by default) records the catalog mapping, the last customer page that finished, the counts and the problems found.
- If the run stops (network error, Ctrl-C, a closed laptop), run the same command again. It continues after the last finished page.
- When a pass has finished, running the command again starts a new full pass. The catalog is always re-synced. Because the import is idempotent, this is how you keep FullRevenue current during the [dual run](https://up.vocostar.com/docs/migrate/dual-run.md); a daily run is safe.
- A state file belongs to one RevenueCat project and one FullRevenue project. Use `--state` with another file, or `--restart`, to import somewhere else.

**Speed:** about 5 requests per customer. RevenueCat allows 480 requests a minute ([rate limits](https://www.revenuecat.com/docs/api-v2)), so expect about 90 customers a minute (100,000 customers take about 18 hours). On a 429 the importer waits for `Retry-After`, and it retries 5xx answers.

## Read the report
```text
Import finished: RevenueCat project proj1ab2c3d4 -> https://fullrevenue.example.com (project projujvzn2wl).

Catalog
  Apps           2 created, 0 already there
  Products       6 created, 0 already there
  Entitlements   1 created, 0 already there
  Offerings      2 created, 0 already there
  Packages       4 created, 0 already there
  SDK keys       2 kept (existing app builds keep working with FullRevenue)

Customers (pass 1, complete)
  1200 customers imported (1180 new, 20 merged with existing ones)
  950 subscriptions, 130 one-time purchases
  310 Google Play subscriptions need a purchase token (add the service account and run again; see "fullrevenue-cli import plan")

Store credentials to re-enter in FullRevenue (they cannot be exported)
  - ...
```
The problem sections are **Store credentials to re-enter**, **Skipped**, **Errors** and **Notes**. Each shows 50 lines; the full list is in the state file. `--json` prints everything.

After the first import, enter each app's store credentials in the dashboard (**Apps** → your app) and **run the import again**. With the credentials in place, FullRevenue:
- confirms each App Store subscription's `original_transaction_id` with Apple, and
- looks up each Google Play subscription's purchase token from its order id.

That is how FullRevenue recognises the imported subscription when the store or the app reports on it later, instead of creating a second one. See [Connect the App Store](https://up.vocostar.com/docs/guides/app-store.md) and [Connect Google Play](https://up.vocostar.com/docs/guides/google-play.md).

## Check the result with import verify
```bash
fullrevenue-cli import verify --rc-project proj... --to https://fullrevenue.example.com
```
For every customer it compares the active entitlements (by identifier), their expiry dates, and how many subscriptions give access. It prints totals for customers, active subscriptions and active entitlements on both sides, then each difference, and exits with `1` when there is one. Purchases made since the last import show up as differences: run the import again, then verify again. `--limit` and `--concurrency` work here too.

## Print the cutover plan
```bash
fullrevenue-cli import plan --to https://fullrevenue.example.com --rc-project proj...
```
It asks only for the FullRevenue key, then prints numbered steps for your project: import status, which apps still need store credentials, the notification URL of each app and the forwarding call, the SDK change, the daily re-import, and the final cutover. The same steps are in the [cutover checklist](https://up.vocostar.com/docs/migrate/cutover-checklist.md).

## Google Play purchase tokens
RevenueCat's [API v2](https://www.revenuecat.com/docs/api-v2) gives Google Play order ids, not purchase tokens, and Google's API needs the token. FullRevenue gets tokens in four ways:
1. **Your service account.** After you add it to the app, the next import looks up tokens by order id with Google's orders API.
2. **A CSV file** you pass with `--google-tokens tokens.csv`, for example an export from RevenueCat support.
3. **Google's next renewal notification** for that subscription, which carries the token.
4. **The app's `syncPurchases()`** call, once after the update.

Until a subscription has its token, its key is `needs_token_refresh:<order id>` and the customer **keeps access**. A later import with the token upgrades the row in place.

The CSV needs a header row. Columns are matched by name, case-insensitive, and separated by commas, semicolons or tabs:

| Meaning | Accepted column names |
|---|---|
| Purchase token (required) | `purchase_token`, `token`, `fetch_token` |
| Order id | `order_id`, `orderid`, `store_transaction_id`, `store_subscription_identifier` |
| App user id | `app_user_id`, `rc_original_app_user_id`, `customer_id` |
| Product id | `product_id`, `product_identifier` |

Each row needs the token plus either an order id, or an app user id and a product id. Renewal order ids like `GPA.1234-5678-9012-34567..0` also match their base order id.
```csv
purchase_token,order_id
abcdefghijk.AO-J1Oz...,GPA.3312-8841-2231-55120
```

## The server endpoints it calls
The importer writes through three FullRevenue endpoints. They are FullRevenue extensions, not part of RevenueCat's API. You can call them yourself, for example to import from your own database. All take a secret key.

**`POST /v2/projects/{project_id}/import/customers`** takes up to 100 customers per call. It needs the `customer_information:customers:read_write` permission.
```bash
curl -s -X POST https://fullrevenue.example.com/v2/projects/$PROJECT_ID/import/customers \
  -H "Authorization: Bearer $SECRET_KEY" -H "Content-Type: application/json" \
  -d '{
  "customers": [{
    "id": "user_123",
    "aliases": ["$RCAnonymousID:0f3c9a..."],
    "first_seen_at": 1719830400000,
    "attributes": [{ "name": "$email", "value": "a@example.com", "updated_at": 1719830400000 }],
    "subscriptions": [{
      "app_id": "app1a2b3c4d", "store": "app_store", "product_identifier": "pro_monthly", "environment": "production",
      "starts_at": 1719830400000, "current_period_starts_at": 1725105600000, "current_period_ends_at": 1727784000000,
      "status": "active", "auto_renewal_status": "will_renew",
      "store_subscription_identifier": "2000000712345678", "original_transaction_id": "2000000612345678"
    }],
    "purchases": [{
      "app_id": "app1a2b3c4d", "store": "app_store", "product_identifier": "lifetime",
      "purchased_at": 1719830400000, "store_purchase_identifier": "2000000512345678", "status": "owned"
    }]
  }]
}'
```
```json
{"object":"import_result","emit_events":false,"customers":[{"id":"user_123","status":"created","subscriptions":1,"purchases":1,"needs_token_refresh":0,"notes":[]}]}
```
- Dates are milliseconds since 1970.
- Subscriptions are keyed the way the stores report them: App Store by `original_transaction_id`, Google Play by `purchase_token` (send it when you have it), others by `store_subscription_identifier`.
- `emit_events` (default `false`): `true` records lifecycle events and queues webhooks as if the purchases just happened.
- `resolve_store_ids` (default `true`): use the app's store credentials, when set, to confirm Apple original transaction ids and look up Google purchase tokens.
- Each customer's `status` is `created`, `updated` or `merged`. Customers that share an alias with an existing customer merge into one.
- Subscriptions that already ended import as expired, so the expiration job sends nothing for old history.

**`POST /v2/projects/{project_id}/import/apps/{app_id}/public_key`** sets an app's public SDK key to the key your shipped builds use. It needs `project_configuration:apps:read_write`. The key must start with the app type's prefix (for example `appl_` for `app_store`, `goog_` for `play_store`), and no other app may use it.
```bash
curl -s -X POST https://fullrevenue.example.com/v2/projects/$PROJECT_ID/import/apps/$APP_ID/public_key \
  -H "Authorization: Bearer $SECRET_KEY" -H "Content-Type: application/json" \
  -d '{"public_key":"appl_AbCdEfGhIjKlMnOp"}'
```
```json
{"object":"public_api_key","id":"pk_app1a2b3c4d","key":"appl_AbCdEfGhIjKlMnOp","environment":"production","app_id":"app1a2b3c4d","created_at":1790798214712}
```

**`GET /v2/projects/{project_id}/import/status`** counts what is in the project and how many Google Play subscriptions still wait for a purchase token. It needs `customer_information:customers:read`.
```bash
curl -s https://fullrevenue.example.com/v2/projects/$PROJECT_ID/import/status -H "Authorization: Bearer $SECRET_KEY"
```
```json
{"object":"import_status","customers":1200,"subscriptions":950,"needs_token_refresh":310,"needs_token_refresh_by_app":{"app9l7z3oij":310}}
```
The full reference is in [REST API extensions](https://up.vocostar.com/docs/api/extensions.md).

## Use it from code
The package exports `runImport`, `formatReport`, `verifyImport` and `buildPlan`:
```ts
import { formatReport, runImport } from "fullrevenue";

const report = await runImport({
  rcKey: process.env.REVENUECAT_API_KEY!, rcProject: "proj1ab2c3d4",
  to: "http://localhost:8787", toKey: process.env.FULLREVENUE_API_KEY!,
  statePath: "./import-state.json",
});
console.log(formatReport(report));
```

## Related
- [Migrate from RevenueCat](https://up.vocostar.com/docs/migrate.md)
- [Dual run](https://up.vocostar.com/docs/migrate/dual-run.md)
- [Cutover checklist](https://up.vocostar.com/docs/migrate/cutover-checklist.md)
- [REST API v2](https://up.vocostar.com/docs/api/rest-v2.md)
- [Authentication](https://up.vocostar.com/docs/api/authentication.md)
