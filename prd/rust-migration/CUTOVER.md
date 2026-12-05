# Mixed-stack cutover rehearsal — Rust API on SQLite (final verification)

Full 128-capture dashboard sweep (64 pages × 1440×1000 and 390×844) with the Leptos release build
behind `scripts/rust/cutover-proxy.mjs`, against the React baseline: React reads the seeded
**Postgres** database, the Rust node reads the **same data imported into SQLite**. Every API
response is attributed to the process that served it via `x-cutover-target`.

- Date: 2026-12-02, branch `rust-migration` at `5ef4b32d`, clean tree; `scripts/rust/check.sh`
  reported `== all gates passed` before the caches were wiped, so this build is cold.
- React baseline: `http://127.0.0.1:5299` (TypeScript e2e on Postgres, React `dist`).
- Rust node: `http://127.0.0.1:8199` (`cargo build --release -p fr-api-node --features sqlite`,
  8m02s cold; since 2026-12-04 SQLite is the only native backend and the flag is gone; `FULLREVENUE_DATABASE_URL=sqlite:/tmp/opencode/e2e-f5b.db`).
- Leptos: `http://127.0.0.1:8092` (release `apps/dashboard-rust/dist`, `API_PORT=8095`).
- Proxy: `http://127.0.0.1:8095`; disposable Postgres on 64021; SQLite imported from it.
- Artifacts: `tools/visual-parity/artifacts/cutover-final5c/`; direct-API spot check in
  `artifacts/sqlite-direct-final5/`.

## Result

| Metric | Value |
|---|---:|
| Dashboard pages captured | 64 (128 captures, 2 viewports) |
| Pages pixel-identical (≤0.1 %) | **128 / 128** |
| Pages failing the pixel budget | **0** |
| Pages whose API calls were all Rust | **64** |
| Pages mixing Rust and TypeScript | **0** |
| Pages whose API calls were all TypeScript | **0** |
| API responses through the proxy | **621** (310/311 per viewport) |
| — served by Rust (SQLite) | **621 (100 %)** |
| — served by TypeScript | **0** |
| API responses at non-200 status | **0** (all 621 were 200; no 500, no 402) |
| Smoke checks | **192 / 192 pass** |
| Routing decisions checked by smoke | **141** |
| Smoke page (`overview`, mixed proxy vs React) | **0.0000 %** |
| Direct-API page (`overview`, SPA → Rust:8199, no proxy) | **0.0000 %** both viewports |
| Live probe on SQLite | **626 / 626** answered, 0 unregistered |

Every dashboard page is served entirely by the Rust node on SQLite, and every response was 200.
Six pages keep the same sub-budget residuals seen against Postgres — `settings-verified`
0.0052 % / 0.0118 %, `settings-collaborators` 0.0026 % / 0.0112 %, `settings-ai` 0.0033 %,
`paywall-templates` 0.0058 % (390 only) — all well under 0.1 %. Every other page is 0.0000 % at
both viewports.

## Import verify

The React e2e seed was copied twice in this run: once right after seeding, and once again after the
TypeScript server generated the weekly digest (see "Same data on both sides"). The final import:

```
$ SOURCE_DATABASE_URL="$CUTOVER_DATABASE_URL" TARGET_SQLITE=/tmp/opencode/e2e-f5b.db \
    node tools/d1/import.mjs --verify
copied 19,201 row(s) across 133 table(s) in 1.6s
foreign keys: ok
verify: row counts and row digests, ordered by primary key
verify: ok (133 table(s), 19,201 row(s))
done
```

The importer reads Postgres values as raw text and converts column by column from the declared
types, then compares every table's row count and a sha256 over its rows ordered by primary key. All
133 tables matched; foreign keys check clean; the SQLite file is 10.3 MB. The first import (right
after seeding) was also `ok` at 19,162 rows — the 39-row difference is exactly the digest the
TypeScript job wrote.

## Same data on both sides

A digest that only one side generates would make the pixels differ for a data reason, so the run
freezes the dataset before capturing:

1. `POST /__jobs/insights` on the TypeScript e2e server generates the week's digest for all 12
   projects (the same job its own tests trigger; the 5-second e2e tick never runs it).
2. The import then copies those `ai_insights` rows into SQLite, and the Rust node's minute digest
   tick finds the week already generated and does nothing (the node log stays empty, and both
   databases still hold 12 rows after the sweep).

Without that step the two sides diverge: the Rust node runs the weekly digest on its minute tick
when `FULLREVENUE_INSIGHTS_DIGEST=on` and a model is configured, while the TypeScript e2e server only
runs it on demand. The first sweep of this run showed it plainly — `overview` at 1440×1000,
**1.5513 %**, React showing the empty "Growth insights" state and Leptos showing the generated
digest ("Revenue: $120 …"). That is a data-state difference, not a render, proxy or field defect;
after the digest was generated on both sides the page is 0.0000 %.

## SQLite refusal of a Postgres URL

The SQLite build refuses a `postgres://` URL at the first database access
("this build stores data in SQLite …"), while the liveness routes keep answering; with
`sqlite:/tmp/opencode/e2e-f5b.db` it opens the file and `/readyz` answers 200. This was verified in
the previous rehearsal with the same build configuration.

## Exact commands

```bash
cd /home/mabza/.t3/projects/fullrevenue

# 1. Disposable Postgres + the e2e seed (React baseline data).
docker rm -f fr-cutover-final5 2>/dev/null || true
docker run -d --name fr-cutover-final5 -e POSTGRES_PASSWORD=postgres -p 64021:5432 postgres:16-alpine
export CUTOVER_DATABASE_URL='postgres://postgres:postgres@127.0.0.1:64021/postgres'
E2E_DATABASE_URL="$CUTOVER_DATABASE_URL" FULLREVENUE_EE_DEV=true PORT=5299 \
  pnpm --filter @revenuedot/dashboard e2e:server

# 2. Generate the week's digest on the TypeScript side so both databases hold it, then copy.
curl -s -X POST http://127.0.0.1:5299/__jobs/insights
SOURCE_DATABASE_URL="$CUTOVER_DATABASE_URL" TARGET_SQLITE=/tmp/opencode/e2e-f5b.db \
  node tools/d1/import.mjs --verify

# 3. Rust node on SQLite with the same e2e switches (no FULLREVENUE_EDITION: self-hosted, gate off).
CARGO_TARGET_DIR=/tmp/opencode/rd-target-final5 cargo build --release -p fr-api-node
FULLREVENUE_DATABASE_URL=sqlite:/tmp/opencode/e2e-f5b.db \
FULLREVENUE_EE_DEV=true FULLREVENUE_ALLOW_SIGNUP=true \
FULLREVENUE_PAY_URL='http://127.0.0.1:5299/pay' \
OPENAI_API_KEY=dummy FULLREVENUE_PAYWALL_MODEL=fake-paywall-model \
FULLREVENUE_ASSISTANT_FAKE=1 \
FULLREVENUE_BENCHMARKS=e2e FULLREVENUE_INSIGHTS_DIGEST=on \
FULLREVENUE_STRIPE_CONNECT_CLIENT_ID=ca_Platform \
FULLREVENUE_STRIPE_CONNECT_SECRET_KEY=sk_live_platform \
FULLREVENUE_STRIPE_CONNECT_TEST_SECRET_KEY=sk_test_platform \
FULLREVENUE_STRIPE_CONNECT_WEBHOOK_SECRET=whsec_platform \
PORT=8199 /tmp/opencode/rd-target-final5/release/fullrevenue

# 4. Probe, proxy (for backend attribution) and the Leptos SPA.
node tools/inventory/probe.mjs http://127.0.0.1:8199
RUST_ORIGIN=http://127.0.0.1:8199 TS_ORIGIN=http://127.0.0.1:5299 PORT=8095 \
  node scripts/rust/cutover-proxy.mjs
API_PORT=8095 node tools/visual-parity/serve.mjs apps/dashboard-rust/dist 8092
# Direct-API spot check (no proxy): API_PORT=8199 node tools/visual-parity/serve.mjs apps/dashboard-rust/dist 8093

# 5. 64-page sweep + smoke.
node tools/visual-parity/run.mjs --a http://127.0.0.1:5299 --b http://127.0.0.1:8092 \
  --viewports 1440x1000,390x844 --routes /tmp/routes-dashboard.json \
  --target-log true --out artifacts/cutover-final5c
PROXY=http://127.0.0.1:8095 TS_ORIGIN=http://127.0.0.1:5299 DASH_ORIGIN=http://127.0.0.1:8092 \
  node scripts/rust/cutover-smoke.mjs
```

## Notes

- The proxy is transparent and is used only so each response carries `x-cutover-target`; every path
  resolved to Rust. The direct-API check (`API_PORT=8199`, no proxy) confirms the same page parity.
- **Capture flake, one run only**: an earlier sweep of this pass showed 28 pages over budget at
  390×844 (0.11–0.93 %). The stored Leptos images rendered in the fallback font (the cropped
  breadcrumb is a grotesque, not Manrope; text 3 px narrower), while React's were Manrope. Re-running
  the same route produced 0.0000 %, and the final full sweep is 0.0000 % at both viewports. It is a
  font-application race in the capture, not a layout regression; the harness's font wait resolves
  before the SPA has applied Manrope on those loads.
- The weekly-digest tick difference documented above is a real behavioural difference between the
  TypeScript e2e server (job only on demand) and the Rust node (minute tick when enabled). It is
  expected for a self-hosted node with `FULLREVENUE_INSIGHTS_DIGEST=on`, and it does not affect the
  imported dataset as long as both sides start from the same rows.

## Per-page result

Diffs are pixelmatch ratios at 1440×1000 and 390×844; budget 0.1 %.

| Page | Rust calls | TS calls | Diff 1440 | Diff 390 | Result |
|---|---:|---:|---:|---:|---|
| account-date-region | 2 | 0 | 0.0000% | 0.0000% | pass |
| account-general | 3 | 0 | 0.0000% | 0.0000% | pass |
| account-interface | 2 | 0 | 0.0000% | 0.0000% | pass |
| account-notifications | 3 | 0 | 0.0000% | 0.0000% | pass |
| account-security | 4 | 0 | 0.0000% | 0.0000% | pass |
| ads | 4 | 0 | 0.0000% | 0.0000% | pass |
| ads-admob | 3 | 0 | 0.0000% | 0.0000% | pass |
| ads-rewards | 6 | 0 | 0.0000% | 0.0000% | pass |
| ai | 4 | 0 | 0.0000% | 0.0000% | pass |
| api-keys | 6 | 0 | 0.0000% | 0.0000% | pass |
| app-detail | 6 | 0 | 0.0000% | 0.0000% | pass |
| apps | 8 | 0 | 0.0000% | 0.0000% | pass |
| attribution | 3 | 0 | 0.0000% | 0.0000% | pass |
| auth-page | 5 | 0 | 0.0000% | 0.0000% | pass |
| benchmarks | 6 | 0 | 0.0000% | 0.0000% | pass |
| billing | 3 | 0 | 0.0000% | 0.0000% | pass |
| catalog-entitlements | 3 | 0 | 0.0000% | 0.0000% | pass |
| catalog-offerings | 6 | 0 | 0.0000% | 0.0000% | pass |
| catalog-products | 7 | 0 | 0.0000% | 0.0000% | pass |
| chart-cohort | 8 | 0 | 0.0000% | 0.0000% | pass |
| chart-detail | 6 | 0 | 0.0000% | 0.0000% | pass |
| charts | 6 | 0 | 0.0000% | 0.0000% | pass |
| currencies | 4 | 0 | 0.0000% | 0.0000% | pass |
| customer-detail | 13 | 0 | 0.0000% | 0.0000% | pass |
| customers | 5 | 0 | 0.0000% | 0.0000% | pass |
| entitlement-detail | 5 | 0 | 0.0000% | 0.0000% | pass |
| experiments | 3 | 0 | 0.0000% | 0.0000% | pass |
| exports | 3 | 0 | 0.0000% | 0.0000% | pass |
| funnels | 6 | 0 | 0.0000% | 0.0000% | pass |
| integration-partner | 5 | 0 | 0.0000% | 0.0000% | pass |
| integrations | 6 | 0 | 0.0000% | 0.0000% | pass |
| lifecycle-customer-center | 3 | 0 | 0.0000% | 0.0000% | pass |
| lifecycle-payment-recovery | 5 | 0 | 0.0000% | 0.0000% | pass |
| lifecycle-refund-control | 5 | 0 | 0.0000% | 0.0000% | pass |
| lifecycle-retention | 4 | 0 | 0.0000% | 0.0000% | pass |
| lifecycle-support | 2 | 0 | 0.0000% | 0.0000% | pass |
| lifecycle-winback | 3 | 0 | 0.0000% | 0.0000% | pass |
| login | 1 | 0 | 0.0000% | 0.0000% | pass |
| new-project | 2 | 0 | 0.0000% | 0.0000% | pass |
| offering-detail | 4 | 0 | 0.0000% | 0.0000% | pass |
| offering-edit | 5 | 0 | 0.0000% | 0.0000% | pass |
| offering-new | 4 | 0 | 0.0000% | 0.0000% | pass |
| overview | 28 | 0 | 0.0000% | 0.0000% | pass |
| paywall-templates | 5 | 0 | 0.0000% | 0.0058% | pass |
| paywalls | 5 | 0 | 0.0000% | 0.0000% | pass |
| product-detail | 8 | 0 | 0.0000% | 0.0000% | pass |
| product-editor | 5 | 0 | 0.0000% | 0.0000% | pass |
| receive-project | 3 | 0 | 0.0000% | 0.0000% | pass |
| settings | 3 | 0 | 0.0000% | 0.0000% | pass |
| settings-ai | 3 | 0 | 0.0033% | 0.0000% | pass |
| settings-audit | 4 | 0 | 0.0000% | 0.0000% | pass |
| settings-benchmarks | 5 | 0 | 0.0000% | 0.0000% | pass |
| settings-blocked | 3 | 0 | 0.0000% | 0.0000% | pass |
| settings-brand | 4 | 0 | 0.0000% | 0.0000% | pass |
| settings-collaborators | 4 | 0 | 0.0026% | 0.0112% | pass |
| settings-domains | 3 | 0 | 0.0000% | 0.0000% | pass |
| settings-export | 4 | 0 | 0.0000% | 0.0000% | pass |
| settings-verified | 11 | 0 | 0.0052% | 0.0118% | pass |
| signup | 1 | 0 | 0.0000% | 0.0000% | pass |
| targeting | 5 | 0 | 0.0000% | 0.0000% | pass |
| web | 3 | 0 | 0.0000% | 0.0000% | pass |
| web-discounts | 3 | 0 | 0.0000% | 0.0000% | pass |
| webhook-new | 3 | 0 | 0.0000% | 0.0000% | pass |
| webhooks | 6 | 0 | 0.0000% | 0.0000% | pass |

## Blockers

None for this rehearsal: 64/64 pages fully Rust on SQLite, 621/621 API responses 200, 128/128
captures within budget, probe 626/626, smoke 192/192. The only TypeScript surface is the one
documented for the Postgres build (`PATCH` entity verbs, Slack, `stripe_connect`, dashboard HTML),
none of it reached by the dashboard.
