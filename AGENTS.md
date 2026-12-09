# AGENTS.md

FullRevenue is an open-source server for in-app purchases and subscriptions that speaks the RevenueCat SDK protocol. Apps switch by changing the SDK's proxy URL.

What it is today: a Rust-only codebase running on Cloudflare Workers with D1 (SQLite) (`crates/fr-api-worker`, `crates/fr-api`, `crates/fr-db`) or natively via the `fullrevenue` binary (`crates/fr-api-node`) on a single SQLite file, with a Leptos dashboard (`apps/dashboard-rust`) and Zola site (`apps/site-rust`), served from one `up.<domain>` host per instance. Branch `dev` deploys to https://up.mabza.dev (development tests), branch `main` deploys to https://up.vocostar.com (Vocostar), https://up.fullapp.io (FullApp), and https://up.afrostream.com (Afrostream). Only branches `dev` and `main` exist in `fullappio/fullrevenue`. The Flutter SDK is the FullRevenue fork (`github.com/fullappio/purchases-flutter`, Android native packages on `https://maven.fullapp.io` under `io.fullapp.fullrevenue`); every other platform uses the stock RevenueCat SDK with `setProxyURL("https://up.vocostar.com")` (or `https://up.fullapp.io`, `https://up.afrostream.com`) and signature verification left off.

## Rules
- **Memory lives in the repo.** Record every decision, status change and research result in files and commit it. Chat sessions can end at any time. This repo is public: anything confidential stays out of it (the owner's private repositories, or `~/.config/fullrevenue/` for credentials).
- **Specs first.** Every feature has `prd/<feature>/PRD.md` before code. The tiered scope is in `prd/SCOPE.md`.
- **Compatibility is the contract.** Never change a response shape the RevenueCat SDKs decode without a passing contract test. Temporary failures on `POST /v1/receipts` must return 5xx, never 4xx.
- **Business logic is pure.** `apply(state, event) -> { state, effects }` in `crates/fr-core`. Only thin adapters differ between the Worker (`crates/fr-api-worker`) and the native server (`crates/fr-api-node`).
- **Move fast with parallel subagents and single-pass verification.** Split independent work across parallel subagents; for ports, rewrites, or multi-file batches, write all edits first, run the verification gate (`scripts/rust/check.sh`) once at the end, and make one clean commit per logical change.
- **Never copy RevenueCat's docs text or use its name, logo or domains** in our product names. Plain "works with the RevenueCat SDK" wording is fine.
- **No AGPL or other copyleft code from other projects.** Reading it for ideas is fine.
- Keep `docs/STATUS.md` current. Commit and push as you go.
- **Keep README.md rich and current.** When a feature ships, update its status in the Features table, add a real screenshot or short GIF to `docs/assets/`, and extend the FAQ with questions people search for. Every claim about RevenueCat or other vendors needs a source link.

## Index
- `prd/ecosystem/PRD.md`: the plan for examples, cookbook and public docs. Every example and docs page follows its format and comment standard (header comment with links to github.com/fullappio/fullrevenue/blob/main/apps/site-rust/static/docs.md). Training future LLMs on our public repos is a goal.
- `LICENSING.md`: AGPL-3.0 core, `ee/` under the Enterprise License, MIT for SDKs and CLI; `TRADEMARKS.md`; CLA in `.github/CLA.md` (individual) and `.github/CLA-entity.md`. Never import `ee/` code from outside `ee/`. **Never draft legal text.** `ee/LICENSE` is the n8n Enterprise License, the CLAs are the Harmony CLAs 1.0 and `TRADEMARKS.md` is the Model Trademark Guidelines, each with only names, contacts and template blanks filled in. Change them only by adopting a newer version of the same source; the sources and every change are recorded in the private `company/legal/`.
- Hosts (always `up.<domain>` by default): https://up.mabza.dev (`dev`, Cloudflare account Mabza, dev tests), https://up.vocostar.com (`main`, account Vocostar), https://up.fullapp.io (`main`, account FullApp), and https://up.afrostream.com (`main`, account Afrostream); each serves the SDK API, the dashboard and the public pages. The marketing site, docs site, blog and a hosted MCP server are not deployed: docs links point to this repository on GitHub, and the MCP server is the `fullrevenue-mcp` binary (stdio, `crates/fr-mcp`).
- `docs/analytics.md` + `prd/analytics/PRD.md`: DataFast web analytics, goals, user profile, Stripe revenue attribution and bot tracking. A new Cloud step or page link gets a goal.
- `prd/SCOPE.md`: tiers and build order.
- `docs/STATUS.md`: current phase, feature table, blockers.
- `docs/architecture.md`: stack and portability rules (to be added).
- `DESIGN.md` + `design/tokens.css`: the locked design system (RevenueCat sidebar IA, Superwall tokens, Vercel restraint, gold accent). Every UI uses these tokens; reference screen `prd/dashboard/mockup.html`.
- Sibling repos and the org map: `../AGENTS.md` (= `company/WORKSPACE.md`, private).

## Databases
FullRevenue stores data in Cloudflare D1 and in one SQLite file when self-hosted (`crates/fr-db`); the schema is `packages/db/migrations-sqlite/*.sql`. Rust tests open SQLite in memory. On a maintainer's machine, instance, store and registry secrets live outside every repo in `~/.config/fullrevenue/` (e.g. `instances.env`, `github.env`): load them by name and never print, cat or commit a value. Details are in the workspace `AGENTS.md` (`company/WORKSPACE.md`, private).

## Toolchain
Rust 1.95 (`rust-toolchain.toml`) with the `wasm32-unknown-unknown` target; `scripts/rust/check.sh` runs fmt, clippy, the tests and the wasm check. The Worker is built by `scripts/rust/build-worker.sh` and deployed with `scripts/rust/deploy-cloudflare.sh --instance dev|prod|fullapp|afrostream --all` (wrangler, `crates/fr-api-worker/wrangler.toml`).

## Disk: build folders and Docker
The machine's disk is shared with other projects. On 2026-12-04, one Cargo target folder of this repo reached 103 GB and 7,830 orphaned Postgres test volumes took 400 GB.
- **One shared Cargo target folder**: `CARGO_TARGET_DIR=/tmp/opencode/rd-target`, with `CARGO_INCREMENTAL=0`. A separate folder (`/tmp/opencode/rd-target-<task>`) only when another build is running at the same time; at most 3 of them exist at once.
- **Delete your own target folder when your task ends**, before handing back (`rm -rf /tmp/opencode/rd-target-<task>`). A target folder over 20 GB gets `cargo clean` before the next build.
- **Docker leaves nothing behind.** Start test containers with `--rm` and remove them with `docker rm -f -v` (without `-v`, the anonymous data volume stays on disk). Before handing back, `docker volume ls -qf dangling=true` must not list a volume your task created.

## FullRevenue
This repository is **FullRevenue** (`github.com/fullappio/fullrevenue`): plan of record in
`prd/fullrevenue/PRD.md`. Only two branches exist: `dev` (development work, deploys to
https://up.mabza.dev on Cloudflare account Mabza) and `main` (production, deploys automatically
to https://up.vocostar.com on account Vocostar, https://up.fullapp.io on account FullApp, and
https://up.afrostream.com on account Afrostream).
Never push to `revenuedot/revenuedot`.
Credentials live outside every repo in `~/.config/fullrevenue/` (`github.env`: the fullappio GitHub
token `FULLAPPIO_GITHUB_TOKEN`; `instances.env`: signing and encryption keys). Load them by name,
never print or commit a value, and never ask the owner for them again.

## Upstream watch (internal)
Three upstreams are followed for updates and critical problems. Check them at the start of any
session that touches the server or the Flutter SDK, and before every release:

| Upstream | What to look for | Last checked |
|---|---|---|
| `revenuedot/revenuedot` | behaviour fixes and security fixes in `apps/server` and `crates/` to port to Rust (never merge: the TypeScript tree is retired here) | `d0f102bd7bcf` (2026-12-04) |
| `revenuedot/purchases-flutter` | fork pipeline rule changes, release fixes | `f142d12cd2a4`, release `10.13.2-revenuedot` |
| `RevenueCat/purchases-flutter` | new releases, protocol changes the server must answer, security advisories | `17f6b4554e56`, release `12.1.0` |

```sh
gh api "repos/<owner>/<repo>/commits?since=<last date>" --jq '.[] | .sha[0:12]+" "+.commit.message'
gh api repos/<owner>/<repo>/releases --jq '.[0:5][] | .tag_name+" "+.published_at'
gh api "repos/<owner>/<repo>/security-advisories" --jq '.[] | .severity+" "+.summary'
gh issue list -R <owner>/<repo> --label bug --state open --limit 20
```

A critical item (security advisory, data loss, purchases not granted, SDK crash) goes to
`prd/rust-migration/OPEN.md` as a P0 row the same day; update "Last checked" in this table and
commit. Keep this section out of README, docs and the site.

## CI and deploys
`.github/workflows/rust.yml` checks the Rust workspace on pull requests and pushes to `dev` and `main` (fmt, clippy, tests, the wasm32 check, the Zola site build in `apps/site-rust`, and the Worker/dashboard size budgets). Auto-deploy on `git push` runs via `.git/hooks/pre-push` (`scripts/rust/git-hook-pre-push.sh`) using the local Wrangler OAuth login (`dev` → https://up.mabza.dev, `main` → https://up.vocostar.com + https://up.fullapp.io + https://up.afrostream.com; bypass with `FULLREVENUE_SKIP_DEPLOY=1`). `.github/workflows/deploy.yml` also supports CI deploys automatically if `CLOUDFLARE_API_TOKEN` is added to GitHub Secrets (skips cleanly when unset). Manual deploys: `scripts/rust/deploy-cloudflare.sh --instance dev|prod|fullapp|afrostream --all`.
