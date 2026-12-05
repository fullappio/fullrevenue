# Rust migration — status and block burndown

Plan: `prd/rust-migration/PRD.md`. Evidence: `prd/rust-migration/EVIDENCE.md`. Branch: `rust-migration`. Product freeze: on (security fixes only).
UI: Leptos everywhere. SAML: single TS exception if the Rust spike fails.

## Coverage

- Routes TypeScript : **1008 paires method+path** ; sonde live : **626 / 626** répondues ; 6 actions en boucle vérifiées en direct
- Parité visuelle **avec Rust sur SQLite/D1** : **128 / 128 captures ≤ 0,1 %**, 64 pages 100 % Rust, **621/621 réponses API Rust** ; import Postgres→SQLite vérifié (133 tables, 19 201 lignes) ; D1 local : signup/login/session OK, dont le cœur SDK et les lectures dashboard (`COVERAGE.md`).
- Pages dashboard portées : 11 routes ; pages site : 104 routes.
- **Postgres retiré de la pile Rust (2026-12-04)** : natif = SQLite (self-host, tests), wasm = D1 (Worker de production). Plus de `tokio-postgres`, de Hyperdrive, de migrateur Drizzle ni de features `sqlite`/`d1`. Le serveur TypeScript garde son Postgres jusqu’à la bascule ; `tools/d1/import.mjs` le lit une fois pour remplir D1.

## Blocks

| Block | Scope | Owner | State | Gate |
|---|---|---|---|---|
| B0 | Workspace, toolchain, CI, status | main | done | `cargo test` green |
| B1 | `fr-core` + `fr-paywalls` : domaine pur, paywalls | main + agents | done (74 + 26 tests) | 13 793 documents paywall différentiels = 0 écart |
| B2 | `fr-db`: migrator Drizzle + modèles typés de la tranche SDK | main | done (15 tests, docker PG) | 46 migrations, 116 tables, wasm green |
| B3 | Dashboard Leptos : 38 pages + onglets Settings | agent | **0.0000 %** sur 38 pages (1440 + 390), résiduels < 0,04 % | `check.sh` complet vert |
| B4 | Visual parity harness (Playwright + pixel diff, 2 base URLs) | main | done | TS vs TS: 7 routes, 0 fail |
| S1/S4 | Worker Rust: axum + Hyperdrive + taille wasm | agent | done | 1.02 MiB brut / **389 KiB gzip**, 6.3 % du budget |
| S-stores | Apple JWS : x5c, chaîne P-256/P-384, OIDs Apple, racine G3, Xcode | agent | done (23 tests) | interop jose bidirectionnelle |
| B5 | `fr-api`: SDK + v1/v2 + notifications + delivery + web billing + imports/exports/moves + experiments + analytics + checkout | main + agents | (223 unit + 30 suites) | **cutover 63/64 pages, 83.5 % API Rust** |
| B6 | `fr-stores` + `fr-secrets` (AES-GCM, rotation, hints) | agents | done (325 + 36 tests) | glue DB/routes : secrets, gateways et état Worker/Node (`EVIDENCE.md` §3ao) |
| B7 | `fr-charts` + API charts v2 (43 graphiques, saved/annotations) | agent | done (charts 109/109 differential) | rollup builder/tick à faire |
| B8 | Assistant DO + turn loop + 33 real tools + MCP 42 tools + route auth | agents | done (192 + 75 + 18 tests) | HMAC approvals, audit, API tool routes gaps |
| S3 | Email Sending Rust | agent | spike done (63 Ko gzip, .eml local) | DKIM réel non prouvé |
| B9 | `fr-ee`: licences, OIDC, domaines, SCIM, organisations/rôles | agent | done (organisations 232/232 ; SSO 15 + SCIM 22 routes, 22 tests Postgres, différentiel 38/38) | audit, retention, SAML exception |
| B10 | Site Zola : **552 routes + sorties** (sitemap, robots, 404, redirects, llms) | agent | done (0.0000 % 1440 + 390, full page) | recherche Pagefind à brancher, analytics |
| B11 | archive core + CLI | agents | done (69 + 28 tests, CLI 1.21 MiB) | DB/HTTP execution à faire |
| B12 | Cutover | — | pending | 14 days clean |

## Environment

- Rust 1.95, target `wasm32-unknown-unknown`, trunk installed, docker available, Node 24 + pnpm.
- `worker` 0.9 (features `tokio-postgres`, `http`, `queue`), `tokio-postgres` 0.7 with `js` on wasm.
- Dashboard is excluded from the root workspace (wasm-only) and lives in `apps/dashboard-rust`.

## Rules

- Wire compatibility is the contract: JSON shapes and `Date.toISOString()` formatting (3 ms digits, `Z`).
- No I/O, clock or randomness in `fr-core`.
- One writer per database during the double run.
- Every block lands with its tests; no block is "done" on a build alone.