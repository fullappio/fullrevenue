# Rust migration — state report

Branch `rust-migration`. This is the running status; `STATUS.md` is the block burndown,
`EVIDENCE.md` holds the commands and outputs behind every claim, `PROBE.md` is the live route
measurement, `CUTOVER.md` the rehearsal, and `OPEN.md` the functional gaps that remain.

## Where it stands

**The TypeScript API surface is fully answered by Rust, and the dashboard is pixel-identical.**

| Measure | Result | How |
|---|---:|---|
| TypeScript routes answered by the Rust router | **626 / 626** | `tools/inventory/probe.mjs` against a live node (`PROBE.md`) |
| Dashboard pages ≤ 0.1 % pixel diff, **Rust on SQLite/D1** | **128 / 128** (64 pages × 1440×1000 and 390×844) | `tools/visual-parity/run.mjs`, identical data imported and verified |
| Pages fully served by Rust | **64 / 64** (0 mixed, 0 TypeScript) | cutover proxy attribution |
| API responses served by Rust | **621 / 621**, all 200 | cutover proxy attribution |
| Postgres → SQLite import | **133 tables, 19,201 rows**, counts + sha256 digests match | `tools/d1/import.mjs --verify` |
| D1 end to end | signup 201 → login 200 → session 200 on `wrangler dev` + D1 | local D1, 133-table schema |
| Cutover smoke | **192 / 192**, 141 routing decisions, `overview` 0.0000 % | `scripts/rust/cutover-smoke.mjs` |
| Final gate | `scripts/rust/check.sh` → `== all gates passed` | fmt, clippy, workspace tests, wasm32, dashboard build |

## What runs as Rust today

| Surface | State |
|---|---|
| `fr-core` | types, dates, entitlements, customer-info, commission, tax, events/apply, StoreKit, paywalls |
| `fr-db` | Drizzle-compatible migrator (46 migrations, 116 tables) and every query the API uses, pooled self-host / Hyperdrive Worker |
| `fr-charts` | all chart modules, 43 definitions, rollups, cohorts, share cards |
| `fr-stores` | Apple (JWS/ASN/Server API/ES256/Connect listings), Google Play, Stripe (+catalog), Galaxy, Amazon RVS, archive S3/R2/disque |
| `fr-paywalls` | validation, templates, 55 icons |
| `fr-ee` | licences, OIDC SSO, SAML metadata (sign-in stays the agreed TypeScript exception), SCIM, domains, SCIM tokens, role mappings |
| `fr-assistant` | turn loop, tools/approvals, Durable Object, transcript |
| `fr-api` | the whole v2/v1/auth surface: SDK, auth, catalog reads/writes, customers, lifecycle, ads/AdMob/SSV, benchmarks, chart shares, paywalls, funnels, experiments, targeting, webhooks, integrations (36 partners + delivery), data exports (CRUD + runner, S3/GCS/Azure/email), imports/exports/moves, analytics, billing + plan gate + dunning + digest ticks, Paddle (client + webhooks), Amazon SNS, Galaxy ISN, EE routes |
| `fr-api-node` | single self-host binary, every seam (stores, archive, mail SMTP, SSO, ads, moves) |
| `fr-api-worker` | one Worker: API + Leptos assets + site, Hyperdrive, Durable Object, R2, Email Sending, cron (deliveries, integrations, moves, exports, billing, benchmarks) |
| `apps/dashboard-rust` | Leptos CSR: 57 pages + 7 settings tabs, every project and account route |
| `apps/site-rust` | Zola: all 552 content routes, docs/blog from Markdown, sitemap/robots/404/redirects/llms, Pagefind |

## How to verify

```bash
scripts/rust/check.sh                 # fmt, clippy, workspace tests, wasm, dashboard build
node tools/inventory/probe.mjs URL     # every TypeScript route against a running node
node tools/inventory/gap.mjs           # static diff, for a tree that is not running
node tools/visual-parity/run.mjs --a <react> --b <spa> --user … --password …
scripts/rust/cutover-proxy.mjs         # mixed proxy; reads the probe's rust-routes.json
```

## What remains

`OPEN.md` carries the list with impact and next step. In short:

- **Providers**: Paddle has no client (notification settings and listings answer the documented
  unsupported message); Amazon/Galaxy credential checks still say `unreachable`.
- **Cloud**: dunning emails (`payment_failed`/`unpaid`/`recovered`); `pausedProject` is not applied to
  scheduled exports or the SDK event fan-out.
- **Exports**: Parquet, GCS service-account JSON, mid-run resume, per-app commission tiers.
- **AI**: `ai/insights/refresh` generation; images reach the model as file names.
- **Product details**: Customer Center translations, bundled sample apps, store product *writes*,
  mail `headers`/`from_name` (one-click unsubscribe).
- **Accepted**: SAML sign-in, Pagefind, DataFast (third-party JS).

## Production flip

Still TypeScript in production. The target is now **D1**, not Hyperdrive: `DEPLOY.md` and
`scripts/rust/deploy-cloudflare.sh` (`--check`, `--schema`, `--import`, `--deploy`, `--smoke`) carry
the whole flip. The missing inputs are the owner's: a Cloudflare API token + account id, the
production signing/encryption and Stripe secrets, the domain/DNS decision, R2 and email settings, and
a Railway snapshot to import.

## Risks proven or retired

- Workers asset limit: retired (wasm-opt + strip, dashboard 3.0 MB gzip).
- Hyperdrive from Rust: retired (live workerd queries).
- Durable Object SQLite + WebSocket: retired (persistence and broadcast proven).
- Email Sending: binding and SMTP driver ported; a real inbox/DKIM check stays in the flip checklist.
- Worker size: ~3.9 MB gzip for the full Worker, inside the 6 MB budget.