# fr-mcp

FullRevenue's MCP server in Rust: 42 tools over stdio, for Claude, ChatGPT, Cursor and any other MCP client. It is the Rust replacement for the hosted TypeScript server in [`crates/fr-mcp`](https://github.com/fullappio/fullrevenue/tree/main/crates/fr-mcp), started with the read-only slice from `prd/rust-migration/PRD.md` phase 5 and extended with the v2 read surface and the write actions `crates/fr-api` serves today.

Built on [`rmcp`](https://crates.io/crates/rmcp) 3.12 (the official Rust MCP SDK, spec `2026-07-28`). The binary serves stdio locally or from a self-hosted machine and talks to REST API v2 exactly like the TypeScript server.

## Tools

39 read-only tools and 3 write tools. Every project tool accepts an optional `project_id`; without it the server calls `GET /v2/projects` and uses the only project the key can see, or explains how many projects it found. `list-projects` and `list-charts` are account- or catalog-level and take no project.

### Account and health

| Tool | API call | Notes |
|---|---|---|
| `list-projects` | `GET /v2/projects` | paged with `limit` and `starting_after` |
| `get-setup-health` | `GET .../setup_health` | store credentials, notifications, webhook delivery; Rust name for the hosted `get-project-health` |
| `get-metrics` | `GET .../metrics/overview` or `.../metrics/history` | `metric` selects history; `days` 1–366; `environment` production/sandbox |

### Catalog

| Tool | API call | Notes |
|---|---|---|
| `list-apps` / `get-app` | `GET .../apps`, `.../apps/{id}` | store type, identifiers, public SDK key |
| `list-products` / `get-product` | `GET .../products`, `.../products/{id}` | `expand` app, indicative_price, store_details |
| `list-entitlements` / `get-entitlement` | `GET .../entitlements`, `.../entitlements/{id}` | `expand` product(s) |
| `list-offerings` / `get-offering` | `GET .../offerings`, `.../offerings/{id}` | `get-offering` expands packages and products by default |

There is no package detail route: a package is read inside `get-offering`.

### Customers and transactions

| Tool | API call | Notes |
|---|---|---|
| `list-customers` | `GET .../customers` | `search` (app user id, email, transaction id), `limit` 1–100 (default 20), `starting_after` |
| `get-customer` | `GET .../customers/{id}` plus `/subscriptions` and `/purchases` | merges the three; a 403 on the optional lists stays nested under the field |
| `list-transactions` | `GET .../transactions` | `environment`, `customer`, paged newest first |
| `list-customer-events` | `GET .../customers/{id}/events` | `type` list, `include_paywall_events`, `environment` |
| `list-customer-subscriptions` / `list-customer-purchases` | `GET .../customers/{id}/subscriptions`, `.../purchases` | separate scopes; `environment` |

### Charts

| Tool | API call | Notes |
|---|---|---|
| `list-charts` | none | reads the shared `fr-charts` catalog: names, groups, units, dimensions, selectors |
| `get-chart` | `GET .../charts/{chart_name}` | resolution, dates, currency, environment, filters, selectors, segment, aggregate, annotations |
| `get-chart-options` | `GET .../charts/{chart_name}/options` | filter and segment values, resolutions, selectors |
| `list-saved-charts` / `get-saved-chart` | `GET .../saved_charts`, `.../saved_charts/{id}` | named chart views |

### Webhooks

| Tool | API call | Notes |
|---|---|---|
| `list-webhooks` | `GET .../webhooks` | per-event delivery switch states |
| `list-webhook-integrations` / `get-webhook-integration` | `GET .../integrations/webhooks`, `.../{id}` | signing secrets are never returned |
| `list-webhook-deliveries` / `get-webhook-delivery` | `GET .../webhooks/{id}/deliveries`, `.../{delivery_id}` | `status` pending/delivered/failed/held; the detail needs the write scope |

### Experiments, audiences and growth

| Tool | API call | Notes |
|---|---|---|
| `list-experiments` / `get-experiment` | `GET .../experiments`, `.../{id}` | enrollment order, variants, status |
| `get-experiment-results` | `GET .../experiments/{id}/results` | `environment`, `paywall` all/viewed/not_viewed, `platform`, `country` |
| `list-audiences` / `get-audience` | `GET .../audiences`, `.../{id}` | `expand` stats, customer_sample, used_by |
| `list-audience-filter-options` | `GET .../audiences/filter_options` | `fields` list |
| `get-ads-overview` | `GET .../ads/overview` | `range` 7d/28d/90d/12m, `environment`, `app_id` |
| `get-attribution-report` | `GET .../attribution/report` | `group_by` media_source/campaign/ad_group/keyword, dates, `media_source` |
| `get-benchmarks` | `GET .../benchmarks` | `category`, `platform`, two-letter `country`; Cloud-only feature |

### Exports

| Tool | API call | Notes |
|---|---|---|
| `list-exports` / `get-export` / `get-latest-export` | `GET .../exports`, `.../exports/{id}`, `.../export` | requires the project read_write scope |

### Writes

All three are `POST` with an empty JSON body, annotated `readOnlyHint: false`, `destructiveHint: false`, `idempotentHint: false`, `openWorldHint: false`, so the client asks the user before running them.

| Tool | API call | Notes |
|---|---|---|
| `start-experiment` | `POST .../experiments/{id}/actions/start` | starts a draft or resumes a paused experiment |
| `pause-experiment` | `POST .../experiments/{id}/actions/pause` | enrolled customers keep their variant |
| `retry-webhook-delivery` | `POST .../webhooks/{id}/deliveries/{delivery_id}/retry` | 409 while a send holds the lease |

Reads are annotated `readOnlyHint: true`, `destructiveHint: false`, `idempotentHint: true`, `openWorldHint: false`. Every schema is a closed object (`additionalProperties: false`) and no tool takes a credential.

## Gaps

**Write tools that exist only in the TypeScript API** (so they are not sent to a route `crates/fr-api` does not serve):

- `grant-customer-entitlement` / `revoke-customer-entitlement`: only in `apps/server/src/routes/v2/customers.ts`; `crates/fr-api/src/customers.rs` is read-only today.
- `create-product`, `attach-products-to-entitlement`, `set current offering`: `crates/fr-api/src/catalog.rs` serves catalog reads only; the TypeScript routes have the writes.
- `import StoreKit products`: no import route exists in `crates/fr-api`.
- `send-test-webhook` and full-integration replay exist in `crates/fr-api` (`webhooks_write.rs`) but are not part of this slice; only single-delivery retry is exposed.

**Reads that are not exposed:**

- Imports (`GET /v2/imports`, `GET /v2/imports/{id}`) need a dashboard session cookie or an `fri_` import token, not a secret key, so a bearer-key MCP call would answer 401. `crates/fr-api` has no project-level import-status route.
- Chart and saved-chart routes live in `apps/server` (`routes/v2/charts.ts`, `saved-charts.ts`), not yet in `crates/fr-api`; the tools work against Cloud and against a self-hosted TypeScript server, and start working against the Rust server when those routes are ported.

**Still absent by design:** OAuth 2.1 / protected-resource metadata, HTTP streamable transport, per-tool `_meta.securitySchemes`, and an approval UI (the client's own confirmation is the gate for the three writes).

## Configuration

Environment only, like the hosted server:

```sh
export FULLREVENUE_API_KEY=sk_...            # required to serve; a project secret key
export FULLREVENUE_API_URL=https://up.vocostar.com   # default; set it for self-host
fullrevenue-mcp
```

The key is sent as `Authorization: Bearer`. It is never printed: `HttpApi`'s `Debug` redacts it, and startup/transport errors go to stderr because stdout is the MCP channel. A missing key exits 2 before the SDK starts; a self-hosted URL with a path prefix is supported, trailing slashes are ignored, and a non-http(s) URL or one with a query/fragment is refused.

`--selftest` lists the tools and exits without reading the environment. `--selftest --json` prints the registry in the `tools/list` shape; that output is the committed snapshot at `tests/snapshots/tools.json`.

## Development

```sh
cargo test -p fr-mcp                      # 75 tests, no network
cargo clippy -p fr-mcp --all-targets -- -D warnings
cargo build --release -p fr-mcp           # 6.3 MB with LTO + strip
```

Tests use an in-crate `FakeApi` that records the exact method, path, query and JSON body of each request; the HTTP transport is only built behind the `native` feature (default). Pinned by tests: the registry order and 42 names, every JSON schema (snapshot), read/write annotations, range/enum/unknown-field validation, chart name/filter/selector/segment validation, project resolution, `get-customer` merging and 403 handling, path-segment percent-encoding, write methods and empty bodies, error text for 401/404/409 and network failures, and the binary's `--selftest` mode.

Adding a tool means: a `ToolSpec` in `src/tools.rs` with its schema, a handler in `src/tools/read.rs` or `write.rs`, a dispatch arm, tests, and a regenerated snapshot.