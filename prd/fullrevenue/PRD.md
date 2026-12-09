# FullRevenue — rename, finish the Rust migration, run on our own Cloudflare

Decided 2026-12-04 by the owner. This file is the plan of record; every phase updates its status
line here and commits.

## Goal

FullRevenue is the new name of this project. It works like RevenueCat and RevenueDot for apps
(the RevenueCat SDK protocol is the contract), runs only on the owner's Cloudflare accounts (data
sovereignty: no third-party database, no shared hosting), and is entirely Rust (Cloudflare Worker +
D1, Leptos dashboard). The TypeScript server is removed once every gap in
`prd/rust-migration/OPEN.md` is closed.

## Decisions

| Topic | Decision |
|---|---|
| Name | **FullRevenue** (`fullrevenue` in identifiers, `FULLREVENUE_` for env vars). Every "RevenueDot" name is replaced. |
| Repository | `github.com/fullappio/fullrevenue` (public). `revenuedot/revenuedot` is never pushed again (its `main` still deploys `api.revenuedot.app`). |
| Flutter SDK | `github.com/fullappio/purchases-flutter`, built from `revenuedot/purchases-flutter` by the fork pipeline (`scripts/forks`) with FullRevenue's host and signing key; tags `<version>-fullrevenue`. Other SDK forks: later, same pipeline. |
| Branch `dev` | development work; auto-deploys to **https://up.mabza.dev** (Cloudflare account *Mabza*): Worker `fullrevenue-dev`, D1 `fullrevenue-dev`, R2 `fullrevenue-dev-exports`. |
| Branch `main` | production; auto-deploys in parallel to **https://up.vocostar.com** (Cloudflare account *Vocostar*), **https://up.fullapp.io** (Cloudflare account *FullApp*), and **https://up.afrostream.com** (Cloudflare account *Afrostream*): Worker `fullrevenue`, D1 `fullrevenue`, R2 `fullrevenue-exports`. |
| Hosts | Always `up.<domain>` by default (`up.mabza.dev`, `up.vocostar.com`, `up.fullapp.io`, `up.afrostream.com`). One host per instance serves the SDK API, the dashboard and the public pages. The marketing site, docs site, blog and hosted MCP are not deployed for now: links point to the repository's `docs/` on GitHub. |
| Data | Both instances start **empty**. No import from RevenueDot's Railway Postgres. |
| Signing | One FullRevenue Ed25519 root key, embedded in the forks (public key `BV5ZcomVqOAyW2IczQw/M3JI7zs9tvMb5vKiY1f6uWE=`), set as the Worker secret on both instances so Trusted Entitlements verify on dev and prod. One encryption key per instance. Private values live only in `~/.config/fullrevenue/instances.env` and the Workers' secrets. |
| Schema | `packages/db/migrations-sqlite/*.sql` becomes the schema source once the TypeScript server is gone; new changes are new numbered SQLite files applied with `wrangler d1 migrations apply`. |
| Identifiers | Crates `rd-*` → `fr-*` (`rd_api` → `fr_api`), binary `revenuedot-rust` → `fullrevenue`, cookie `rd_session` → `fr_session`, Auth token prefix `rdat_` → `frat_`, `/.well-known/revenuedot-signing-key` → `/.well-known/fullrevenue-signing-key`, `REVENUEDOT_*` → `FULLREVENUE_*`. RevenueCat wire names the SDKs send or decode (`X-Platform`, `appl_`/`goog_` key prefixes, JSON fields, error codes) do not change. |
| Legal files | Only names in the template blanks change (`TRADEMARKS.md`, CLAs, `ee/LICENSE` licensor). Existing copyright notices are kept; FullRevenue's line is added. No new legal text is drafted. |
| Upstreams | Watched privately by agents (section in `AGENTS.md`): `revenuedot/revenuedot`, `revenuedot/purchases-flutter`, `RevenueCat/purchases-flutter`. Behaviour fixes are ported, never merged blindly. |

## Phases

1. **Cleanup** — done 2026-12-04: the `revenuedot.vocostar.com` deployment (Worker `revenuedot-rust`
   with its Durable Object, custom domain, D1 `revenuedot`, R2 `revenuedot-exports`) is deleted from
   the Vocostar account; the local `wrangler.deploy.toml` is deleted.
2. **Rename** — every RevenueDot name in the repository, per the identifier table above. Gate:
   `scripts/rust/check.sh` green, `git grep -i revenuedot` only in upstream-tracking notes and kept
   copyright lines.
3. **Flutter fork** — `fullappio/purchases-flutter` built, tested (unit tests + leak scan +
   a Test Store purchase against up.mabza.dev), tagged.
4. **Infrastructure** — per-instance deploy (`scripts/rust/deploy-cloudflare.sh --instance dev|prod`),
   GitHub Actions on `dev` and `main` (tests only), custom domains, live smoke after each deploy.
   Deploys run from a maintainer's machine with wrangler's OAuth login: the owner decided
   (2026-12-04) not to create Cloudflare API tokens, so CI holds no Cloudflare credential.
5. **Close OPEN.md** — every row, including the upstream changes since the fork point
   (`2e50dbaf`): #146 chart rollups built in customer batches, #167 Apple notification forwards
   retried when they got no answer. SAML sign-in (row 14) is ported too: no TypeScript exception
   remains.
6. **Remove TypeScript** — `apps/server`, the React dashboard and every TypeScript package the
   Rust build does not need; docs and README describe the Rust product only.
7. **Release** — `dev` and `main` deployed, README/STATUS current, an end-to-end purchase from the
   Flutter fork on both hosts.

## Status

- Phase 1: done (2026-12-04).
- Phase 2: done (2026-12-04) for the Rust tree, docs, site, brand, workflows and root files: crates `fr-*`, binary
  `fullrevenue`, CLI `fullrevenue-cli`, `FULLREVENUE_*` env, `fr_session`, `frat_` tokens. `cargo fmt`, clippy, the
  tests and the wasm32 check pass. `git grep -i revenuedot` still lists, besides upstream notes and copyright
  lines: the TypeScript tree and the paths and names it consumes (`@revenuedot/*` pnpm filters, `REVENUEDOT_*`
  in `ci.yml`/`.env.example`, `deploy/helm/revenuedot`, the npm package `revenuedot`), which go in phase 6; the
  HKDF salt `revenuedot` of sealed secrets, identity tokens and exports (a cross-language constant); and the
  plaintext of test vectors sealed by the TypeScript service. Logo images that draw the old wordmark are
  renamed but not redrawn.
- Phase 3: published (2026-12-04), end-to-end purchase pending. Decision 3 resolved by the Android native chain on our own Maven repository: purchases-android 11.5.0 and hybrid-common 21.3.0 (Android) forked and published to https://maven.fullapp.io (R2 bucket `fullrevenue-maven`, group `io.fullapp.fullrevenue`, versions `<v>-fullrevenue`); `fullappio/purchases-flutter` tag `12.1.0-fullrevenue` uses them, defaults to `https://up.vocostar.com`, keeps iOS stock and signature verification off. Details: `prd/sdk-forks/PRD.md` section 8. Left: the Test Store purchase against up.mabza.dev once the Worker is deployed.
- Phase 4: done (2026-12-04). `scripts/rust/deploy-cloudflare.sh --instance dev|prod --all` (D1
  migrations, dashboard + Worker build, deploy with the custom domain, secrets, smoke). Live and
  empty: https://up.mabza.dev (Worker `fullrevenue-dev`, self-hosted edition with
  `FULLREVENUE_EE_DEV=true`) and https://up.vocostar.com (Worker `fullrevenue`, self-hosted edition,
  no enterprise licence yet). Smoke on both: `/healthz`, `/auth/config`, the signing key
  (`BV5Zcom…`), an SDK call with an unknown key answers 401, the dashboard. The first account
  created on each host becomes its owner; sign-up then closes. Account ids are in
  `~/.config/fullrevenue/instances.env` (`FULLREVENUE_CF_ACCOUNT_DEV/PROD`). `rust.yml` tests `dev`
  and `main`; `deploy.yml` and `publish-image.yml` (TypeScript) are removed.
  Open: Email Sending is bound with `no-reply@mabza.dev` / `no-reply@vocostar.com` senders, not yet
  verified by a real send; enterprise features on prod need a FullRevenue licence key pair
  (`fr-ee` `LICENSE_PUBLIC_KEYS` is empty, so no licence verifies yet): phase 5.
- Phase 5: done (2026-12-05). All `prd/rust-migration/OPEN.md` rows closed in Rust (including chart rollup customer batching, Apple notification forward retries, SAML 2.0 sign-in, and `fr-ee` licence verification), FullRevenue Enterprise licence active on prod, deployed to both https://up.mabza.dev (`dev`) and https://up.vocostar.com (`main`).
- Phase 6: done (2026-12-05). TypeScript tree (`apps/server`, `apps/dashboard`, `apps/site`, `packages/{core,contract,importer}`, TS `packages/db`, `ee/{server,dashboard,test,e2e,scripts}`, `deploy/{helm,terraform,aws-marketplace}`, TS workflows/scripts) removed; Rust-only repository and updated docs.
- Phase 7: next (live end-to-end Flutter purchase on both hosts).
