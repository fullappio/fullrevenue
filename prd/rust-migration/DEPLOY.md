# Production flip runbook — TypeScript Worker → Rust Worker (D1)

**The database is now D1**, not Hyperdrive. The one-command path is
`scripts/rust/deploy-cloudflare.sh` (`--check`, `--schema`, `--import`, `--deploy`, `--smoke`);
the sections below explain what each step does. The Rust Worker has no Postgres or Hyperdrive code
left; the Railway Postgres is read once, by `--import`, to fill D1.

Status (2026-12-04): superseded by `prd/fullrevenue/PRD.md`. The test deployment at
`fullrevenue.vocostar.com` was deleted (Worker, Durable Object, custom domain, D1, R2). FullRevenue
deploys two empty instances instead: `dev` → https://up.mabza.dev, `main` → https://up.vocostar.com;
no FullRevenue data is imported and no DNS change on the former RevenueDot domain happens.

## Inputs only the owner can provide

| Input | Where it comes from | Why |
|---|---|---|
| `CLOUDFLARE_API_TOKEN` | Cloudflare dashboard, Workers Scripts:Edit + D1:Edit | create D1, deploy, secrets |
| `CLOUDFLARE_ACCOUNT_ID` | Cloudflare dashboard | every wrangler call |
| `FULLREVENUE_SIGNING_KEY`, `FULLREVENUE_ENCRYPTION_KEY` | `~/.config/fullrevenue/prod.env` | signatures + sealed secrets |
| Postgres snapshot URL | Railway | one-time import into D1 (`--import`) |


| Input | Where it comes from | Why |
|---|---|---|
| Cloudflare account id | Circo account | every `wrangler`/`cf` command |
| `FULLREVENUE_SIGNING_KEY`, `FULLREVENUE_ENCRYPTION_KEY` | `~/.config/fullrevenue/prod.env` | signatures + sealed secrets |
| Store secrets | same file | Apple/Google/Stripe/Paddle/Roku/Galaxy |
| Stripe Connect platform keys | same file | Connect OAuth |
| R2 bucket name | the account | exports archives |
| Email sender/domain | `vocostar.com` onboarding | Email Sending binding |
| Domains/DNS decision | `app.` / `api.` / site | the actual flip |
| Production DB backup | Railway | rollback |

## Build order

```bash
# 1. Dashboard assets (wasm-opt keeps it under the 25 MiB asset limit)
PATH=/tmp/opencode/binaryen/bin:$PATH scripts/rust/build-dashboard.sh
# → apps/dashboard-rust/dist, ~3 MB gzip wasm

# 2. Site (Zola + Pagefind)
scripts/rust/build-site.sh
# → apps/site-rust/public

# 3. Rust Worker
cd crates/fr-api-worker
worker-build --release
# → build/worker/shim.mjs, ~11.5 MB raw / ~3.9 MB gzip

# 4. Dry-run (no deploy)
wrangler deploy --dry-run
```

The Worker config (`crates/fr-api-worker/wrangler.toml`) contains **placeholders only**:
the D1 `database_id` all zeros (`--schema` writes the real one into the git-ignored
`wrangler.deploy.toml`), R2 bucket `fullrevenue-exports-placeholder`, no account id, no secrets. Replace them
from the inputs above before deploying; never commit real ids or secrets.

## Secrets

```bash
wrangler secret put FULLREVENUE_SIGNING_KEY
wrangler secret put FULLREVENUE_ENCRYPTION_KEY
wrangler secret put FULLREVENUE_STRIPE_CONNECT_CLIENT_ID
wrangler secret put FULLREVENUE_STRIPE_CONNECT_SECRET_KEY
wrangler secret put FULLREVENUE_STRIPE_CONNECT_WEBHOOK_SECRET
# store keys are sealed inside apps.secrets by the dashboard, not Worker secrets
```

## Schema

D1 gets the generated SQLite schema, `packages/db/migrations-sqlite/0000_init.sql` then
`0001_ee.sql` (133 tables), from `scripts/rust/deploy-cloudflare.sh --schema`. The data comes from
the Railway Postgres once, through `--import` (`tools/d1/import.mjs --verify`, which compares every
table's rows and digest after the copy). The TypeScript server's Drizzle migrations stay the source
of the schema until cutover: a new migration means `node tools/d1/schema.mjs` and a new SQLite file.

## Staged flip

D1 is a separate database: until the flip, the TypeScript Worker writes to Postgres and nothing
writes to D1. A phase where both Workers take writes would split the data, so the flip is one short
write freeze, not a gradual canary. **To confirm with the owner before running.**

1. **Rehearsal on a snapshot** — `--schema` and `--import` into a staging D1 from a fresh Railway
   snapshot, deploy the Rust Worker on a staging host, run `--smoke`, the differential corpus and the
   visual sweep against it. Gate: 0 diffs, import `--verify` clean.
2. **Write freeze** — put the TypeScript Worker in maintenance for writes (`POST /v1/receipts`
   answers 5xx, which the SDKs retry; never 4xx), take the final Railway backup.
3. **Final import** — `--import` from that backup into the production D1; `--verify` must be clean.
4. **DNS flip** — move `up.vocostar.com` and `up.vocostar.com` to the Rust Worker, lift the
   freeze. Rollback within the first hours: point DNS back to the TypeScript Worker; writes taken by
   D1 since the flip must then be copied back (no tool for that yet), so the rollback window is
   short and decided in advance.
5. **Site** — deploy `apps/site-rust/public` to the site Worker/Pages project with the 581
   `_redirects` rules. Gate: sitemap 552 URLs, 404 page, CWV, and the full visual sweep.
6. **Decommission** — after 14 clean days, archive the TypeScript Worker and the Railway database,
   remove the cutover proxy, tag the branch.

## Acceptance gates before step 4

- `scripts/rust/check.sh` exits 0 (all tests, clippy, wasm, dashboard build) — **met** on `525cff94`
  (`== all gates passed`, 102 test binaries ok).
- Cutover rehearsal: 64 pages at 1440×1000 and 390×844, all ≤0.1 %; **128/128** met, 64 pages
  fully Rust, 0 on TypeScript after the route surface completed.
- Live route probe: **626/626** TypeScript routes answered by the Rust router (`PROBE.md`).
- `worker-build --release` under 6 MB gzip: ~3.9 MB gzip.
- Load: `scripts/bench` p95 ≤ the TypeScript baseline at concurrency 10 (already 2.7–3.9× throughput).
- Backup/restore rehearsed; schema apply idempotent; rollback DNS tested.

Still required for the flip: the Cloudflare/Railway inputs above. Mail needs `[[send_email]]` in the Worker
(committed with placeholder senders) and, for self-host, `FULLREVENUE_SMTP_URL` (else emails go to the log).

## Known blockers to full Rust

- ~627 API routes remain TypeScript (GAPS.md); the cutover proxy allow-list names every TS-only endpoint.
- Search index (Pagefind) and DataFast analytics are build/third-party JS, not Rust services.
- SAML sign-in is the agreed TypeScript exception; SP metadata is served by Rust.
- Real store/Stripe calls need production credentials; tests use fakes.