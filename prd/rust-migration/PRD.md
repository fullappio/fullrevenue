# PRD — Migration complète de FullRevenue vers Rust, natif Cloudflare

Statut : proposition, 2026-11-30.
Périmètre : `apps/server`, `apps/dashboard`, `apps/site`, `packages/*`, `ee/`, CLI, MCP. Les SDK mobiles (Swift, Kotlin, RN, Flutter, Unity…) restent hors périmètre : ils sont des forks d'API et doivent continuer à parler le même protocole.

## 0. Verdict en une page

- **Faisable.** Toutes les briques nécessaires existent aujourd'hui côté `workers-rs` : Hyperdrive via `worker::Socket` + `tokio-postgres` (feature `tokio-postgres` de la crate `worker`), Durable Objects avec SQLite, Queues, Email Sending (`worker::SendEmail`), Workers AI, assets statiques, cron, et même un adaptateur `axum` sur les types `http`.
- **Mais ce n'est pas un portage, c'est une réécriture.** 127 000 lignes de TypeScript/Astro hors tests, 50 000 lignes de tests, 950 routes, 116 tables, 46 migrations, 39 intégrations, 43 graphiques, 82 pages de dashboard, 56 pages de site.
- **Effort réaliste : 90 à 110 personnes-mois**, soit **15 à 18 mois avec 6 à 7 personnes**, pour la parité complète. Un MVP utilisable (API SDK + cœur + Apple/Google + dashboard en lecture) coûte 25 à 30 pm et sort en 5 à 6 mois avec 4 à 5 personnes.
- **Stratégie obligatoire : étrangleur (strangler), pas big-bang.** Le serveur Rust tourne d'abord en shadow sur `api-rs.vocostar.com`, comparé requête par requête au serveur TS, puis on bascule par projet, avec rollback en une bascule de route. La base Postgres et les migrations SQL restent la source de vérité pendant toute la transition.
- **La partie chère n'est pas Rust, c'est l'UI.** Le dashboard (29 k lignes React) et le site (26 k lignes Astro + contenu) représentent ~40 % de l'effort. Le serveur (46 k lignes + 13,5 k de cœur pur) est le morceau le plus mécanique, parce que l'architecture actuelle a déjà été pensée pour ça : `apply(state, event) -> { state, effects }` pur, adaptateurs minces, fixtures de contrat.
- **Décision à prendre avant de lancer** : Rust *partout* (y compris Leptos pour l'UI) ou Rust *serveur + cœur* avec React conservé. La deuxième option livre 80 % de la valeur en ~40 % du temps. Ce PRD décrit la première, avec un point de sortie explicite vers la seconde (§12).

## 1. Inventaire réel de l'existant (mesuré le 2026-11-30)

| Zone | Fichiers | Lignes hors tests | Lignes de tests |
|---|---:|---:|---:|
| `apps/server` (Hono, stores, services, routes) | 374 | 46 213 | 23 512 (104 fichiers) |
| `apps/dashboard` (React 19, React Router, TanStack Query) | 195 | 28 798 | 11 111 (Playwright) |
| `apps/site` (Astro) | 171 | 25 777 | — |
| `packages/core` (pur, zéro import Node) | 126 | 13 538 | 4 970 |
| `packages/contract` (fixtures SDK, OpenAPI) | 52 | 2 616 | 7 222 |
| `packages/db` (Drizzle, PGlite/Postgres) | 6 | 2 291 | — |
| `packages/importer` | 26 | 2 280 | — |
| `ee/` (orgs, SSO, SCIM, rétention, exports) | ~60 | 5 742 | 3 876 |
| **Total** | | **~127 000** | **~51 000** |

Autres mesures qui pilotent le plan :

- **950 routes HTTP** (`.get/.post/...`, y compris les enregistrements multi-lignes) dans `apps/server/src/routes` + `ee/server` ; l'inventaire généré est dans `prd/rust-migration/ROUTES.md`.
- **116 tables** (`pgTable(` dans `packages/db/src/schema.ts`, 2 138 lignes) et **46 migrations SQL**.
- **39 dossiers d'intégration** dans `packages/core/src/integrations`, 6 familles de stores (`apple`, `google`, `stripe`, `paddle`, `amazon`, `roku`, `galaxy`, `test-store`).
- **43 graphiques** (docs/STATUS.md) et un moteur de rollups SQL (`services/charts`).
- **82 pages** dashboard (`apps/dashboard/src/pages`), **56 pages** Astro, 144 fichiers source dashboard.
- Surface Cloudflare déjà utilisée : Worker + assets, Hyperdrive (Postgres), Durable Object `AssistantAgent` (SQLite), R2 (`EXPORTS`), Email Sending, Workers AI, cron toutes les minutes, Cloudflare for SaaS, cache edge.
- Le cœur est réellement pur : aucun import `node:` ni dépendance runtime dans `packages/core`. C'est le principal actif qui rend ce portage finançable.
- Hachage des mots de passe : PBKDF2. SAML : `@node-saml/node-saml` (le point le plus risqué du portage `ee/`).

## 2. Décisions d'architecture (à valider)

| # | Décision | Justification | Alternative rejetée |
|---|---|---|---|
| AD-1 | **Un seul cœur de handlers**, exprimé sur les types `http` (Request/Response), avec deux adaptateurs minces : `worker` (Workers) et `axum` (self-host) | Reproduit la règle actuelle « logique pure, adaptateurs minces » ; évite deux implémentations métier | Deux serveurs séparés (divergence garantie) |
| AD-2 | **Postgres conservé**, via Hyperdrive, `tokio-postgres` + `worker::Socket` | 116 tables, SQL analytique, verrous consultatifs, JSONB, index partiels : D1 ne fournit pas ça sans réécrire tout le produit | D1 (rewrite massif, perte de `pg_try_advisory_lock`, SQL analytique à refaire) |
| AD-3 | **Dashboard en Leptos CSR/WASM** (SPA), servi par le binding `ASSETS` | Même modèle que la SPA actuelle ; pas de SSR à faire fonctionner sur wasm ; Tailwind reste un outil de build (binaire natif) | Leptos SSR sur Workers (risque inutile), Dioxus/Yew (écosystème plus mince) |
| AD-4 | **Site et docs en Zola** (générateur statique Rust), contenu Markdown conservé | 56 pages majoritairement éditoriales ; Zola est mature, rapide, sans runtime | Réécrire le site en Leptos (coût élevé, aucun gain) |
| AD-5 | **Assistant : Durable Object Rust + SQLite + WebSocket hibernation**, Workers AI via binding | Support `worker` confirmé (`state.storage().sql()`, `#[durable_object]`) | Garder l'assistant en TS (exception documentée si le spike échoue) |
| AD-6 | **Migrations SQL conservées telles quelles**, migrator Rust compatible avec le journal Drizzle (`drizzle.__drizzle_migrations`, `created_at = when`) | Permet TS et Rust d'alterner sur la même base pendant la bascule | Régénérer le schéma (perte d'historique, risque de dérive) |
| AD-7 | **Fixtures RevenueCat = contrat**, plus un harnais différentiel TS↔Rust | La compatibilité filaire est le produit ; une réécriture qui change un octet de réponse casse les SDK | Tests unitaires seulement |
| AD-8 | **Self-host = binaire unique** `fullrevenue` (axum + Postgres), image distroless | Supprime Node du chemin self-host, réduit la surface | Garder Node pour le self-host |
| AD-9 | **SDK mobiles hors périmètre** | Ils sont des forks publiés sur les registres ; le serveur doit rester compatible | Réécrire les SDK en Rust (impossible : ils vivent dans les apps) |
| AD-10 | **`ee/` reste une crate séparée**, jamais importée par le cœur | Reprend la règle de licence actuelle (AGPL cœur, Enterprise `ee/`) | Fusionner `ee/` dans le cœur (viole LICENSING.md) |
| AD-11 | **Pas de `sqlx::query!`** : `tokio-postgres` + `cornucopia` (génération typée hors ligne) | `sqlx` macros exigent un runtime/DB au build, incompatibles wasm | sqlx (compile-time, mais mauvais fit Workers) |
| AD-12 | **Playwright reste** pour l'E2E du dashboard | Outil de test, pas du code applicatif ; il pilote la SPA comme un navigateur | Réécrire les tests en Rust (aucun gain) |

## 3. Architecture cible

```
                    ┌──────────────────────────────────────────────┐
  up.vocostar.com│  Worker "fullrevenue-api" (Rust → wasm)       │
  up.vocostar.com│  ├─ fr-api : routeur (matchit) + handlers    │
                    │  ├─ fr-core : domaine pur (aucune I/O)       │
                    │  ├─ fr-db : tokio-postgres / Hyperdrive      │
                    │  ├─ fr-stores : Apple/Google/Stripe/…        │
                    │  ├─ fr-integrations (39)                     │
                    │  ├─ fr-mail, fr-charts, fr-assistant, fr-ee  │
                    │  └─ ASSETS : dashboard Leptos (wasm/js/css)  │
                    └───────┬───────────────┬──────────────┬───────┘
                            │               │              │
                    Hyperdrive│        R2 EXPORTS     Queues (deliveries,
                            │               │         exports, integrations)
                    ┌───────▼──────┐  ┌─────▼─────┐  ┌─────▼─────┐
                    │ Postgres     │  │ R2 bucket │  │ Consumers │
                    │ (Railway/    │  └───────────┘  └───────────┘
                    │  Neon)       │
                    └──────────────┘
   ┌───────────────────────────┐   ┌──────────────────────────────┐
   │ Worker "site" (assets)    │   │ DO AssistantAgent (Rust,     │
   │ Zola → HTML/CSS/JS        │   │ SQLite, WebSocket hibernation)│
   └───────────────────────────┘   └──────────────────────────────┘
   ┌───────────────────────────┐   ┌──────────────────────────────┐
   │ Worker "mcp" (rmcp)       │   │ Cron * * * * * → tick/scheduled│
   └───────────────────────────┘   └──────────────────────────────┘
```

### Arborescence du dépôt après migration

```
crates/
  fr-core/            # types, events/apply, entitlements, customer-info, charts purs,
                      # paywalls JSON, funnels, experiments, commission, tax, storekit
  fr-db/              # schéma, requêtes, migrator compatible Drizzle, locks
  fr-stores/          # apple, google, stripe, paddle, amazon, roku, galaxy, test-store
  fr-integrations/    # 39 partenaires + adaptateurs "documented webhook"
  fr-mail/            # templates, SMTP (self-host), binding Email (Cloud)
  fr-charts/          # SQL des 43 graphiques, rollups, périodes, devises
  fr-assistant/       # boucle d'outils, caps, approbations, DO
  fr-ee/              # orgs, rôles, SSO (SAML/OIDC), SCIM, rétention, exports
  fr-api/             # routeur + handlers (593 routes), auth, middlewares
  fr-api-worker/      # adaptateur Workers (fetch, scheduled, queue, DO)
  fr-api-node/        # adaptateur axum (self-host, binaire unique)
  fr-cli/             # fullrevenue-cli import/export/move/admin (clap)
  fr-mcp/             # serveur MCP (rmcp)
  fr-contract/        # harnais fixtures + différentiel (crate de test)
apps/
  dashboard/          # Leptos CSR + Trunk/cargo-leptos + Tailwind (build)
  site/               # Zola + contenu Markdown
deploy/
  aws-marketplace/, helm/, terraform/   # inchangés (image = binaire Rust)
docs/                 # inchangé
ee/LICENSE            # inchangé
```

## 4. Plan par phases

### Phase 0 — Fondations et spikes de dérisquage (6 semaines, 3 pm)

Objectif : prouver les 7 points techniques qui peuvent tuer le projet, **avant** d'écrire du métier.

| Spike | Critère de réussite | Repli |
|---|---|---|
| S1 Hyperdrive depuis Rust | 1 Worker Rust lit/écrit Postgres via Hyperdrive : transaction, prepared statements, 100 req/s, p95 < 15 ms côté Worker ; `worker` feature `tokio-postgres` | Si bloquant : garder Postgres mais évaluer un pooler HTTP ; en dernier recours D1 + réécriture analytics (coûteux) |
| S2 DO SQLite + WebSocket hibernation | Un DO Rust reçoit un WS, stocke l'historique en SQLite, reprend après hibernation, diffuse un stream token par token | DO sans SQLite (historique en Postgres) ; sinon assistant TS temporaire |
| S3 Email Sending | `worker::SendEmail` envoie un MIME multipart avec pièces jointes et DKIM correct | Fournisseur HTTP (Resend/Postmark) derrière la même trait `Mailer` |
| S4 Taille et CPU du wasm | Worker complet « API + 5 intégrations + Postgres » < 6 Mo compressé, cold start < 200 ms, CPU d'une requête SDK < 5 ms | Découper en workers (api / webhooks / charts) et feature-gater les intégrations |
| S5 Leptos sur 3 écrans réels | Liste clients virtualisée 10 k lignes, graphique SVG, éditeur de paywall : 60 fps, wasm < 1,5 Mo gzip, DX acceptable | Garder React pour le dashboard (exception AD-3) |
| S6 SSO/SAML en Rust | `samael` (ou équivalent) valide les assertions, la signature, l'audience, le replay, avec les fixtures existantes | SAML reste un petit Worker TS isolé (seule exception) ; OIDC en Rust d'abord |
| S7 Harnais différentiel | Rejouer 1 000 requêtes enregistrées contre TS et Rust, normaliser ids/dates, 0 diff hors liste blanche | Bloque la phase 2 : pas de bascule sans ça |

Livrables : dépôt Cargo, CI (fmt/clippy/nextest/wasm-size), 7 rapports de spike, go/no-go documenté.

### Phase 1 — Cœur pur + base de données (10 semaines, 10 pm)

- `fr-core` : types, `EVENT_TYPES`, `apply(state,event)`, entitlements, customer-info, ids/alias, commission, tax, storekit, anomaly, attribution, benchmarks, expériences, charts purs, modèle de paywall, funnels, customer-center.
- `fr-db` : 116 tables mappées, `cornucopia`/requêtes typées, migrator compatible journal Drizzle, verrous consultatifs, seed de test.
- Modèles Serde **bit-compatibles** : `rename_all`, `skip_serializing_if`, ordre des champs non garanti mais contenu identique ; JSON d'entrée tolérant aux champs inconnus.
- Horloge, aléa et I/O injectés (aucun `SystemTime::now()` dans le cœur) → tests déterministes.
- Portage des tests de `packages/core` + `packages/contract` (fixtures) ; `proptest` sur les transitions d'abonnement et l'arithmétique de devises.
- **Critère de sortie** : les fixtures SDK passent contre le cœur Rust ; 0 import I/O dans `fr-core` ; couverture ≥ 90 %.

### Phase 2 — API SDK + v1/v2 + auth + Apple/Google (16 semaines, 22 pm)

Ordre imposé par le risque produit : d'abord ce que les SDK appellent.

1. `/v1/*` et `/rcbilling/*` : customer info, offerings, receipts, identify, alias, attributs, offres promotionnelles, Test Store, Customer Center, devises, remote config, events, signature Ed25519, ETag, CORS, notifications Apple/Google.
2. Auth : sessions cookies, clés API `sk_`/`pk_`, OAuth (serveur + client), TOTP, PBKDF2, récupération, invitations.
3. `v1 REST` (15 endpoints) puis `v2` (128 endpoints) par domaine : projets, apps, produits, entitlements, offerings, clients, abonnements, transactions, webhooks, exports.
4. Stores : Apple (JWT ES256, vérification x5c ASN v2, App Store Server API), Google (service account, Play Developer API, Pub/Sub OIDC), Stripe (webhooks HMAC, API), Test Store. Paddle/Amazon/Roku/Galaxy en phase 4.
5. Webhooks sortants + livraison (claim, bail 2 min, retry, replay) et le `tick` minimal.
6. Déploiement shadow : `api-rs.vocostar.com`, lecture seule dupliquée depuis le Worker TS, comparaison continue.

**Critère de sortie** : un projet interne bascule son SDK sur Rust et fonctionne 7 jours (purchases Test Store + Apple sandbox + webhooks signés), 0 diff contractuel.

### Phase 3 — Dashboard Leptos (20 semaines, 18 pm, en parallèle de P2/P4)

- Shell : routing, thème/tokens `DESIGN.md`, auth, layout, command palette, notifications.
- Écrans par ordre de valeur : Overview, Customers (liste + fiche + timeline), Catalog, Charts (SVG), Paywalls (éditeur + preview), Settings, Webhooks, Auth, Account, Lifecycle, Experiments, Targeting, Ads, Web, AI.
- Data layer : client HTTP typé généré depuis l'OpenAPI Rust (`utoipa` → TS ? non : types Rust partagés en crate `fr-types` → wasm), cache façon TanStack Query (hand-rolled ou `leptos-query`).
- Composants : équivalents Radix (`leptonic` + ARIA maison), virtualisation, drag & drop de l'éditeur, markdown + coloration (attention à la taille wasm).
- Chat IA : SSE/WebSocket, streaming, cartes d'outils, approbations.
- **Critère de sortie** : parité écran par écran validée par les specs Playwright existantes (elles deviennent le juge), aucune erreur console, thème sombre, largeur téléphone.

### Phase 4 — Longue traîne métier (20 semaines, 30 pm)

- Web billing (Stripe Checkout, liens d'achat, remises, domaines custom), funnels, générateur de paywall IA.
- Charts complets (43), rollups, benchmarks, insights IA, attribution.
- Import StoreKit/CSV, exports/archives R2 (gzip JSONL, manifeste, checksums), moves (serveur + CLI), billing Cloud (Stripe Connect, meter, dunning), payment recovery, refund control, verified metrics (PNG OG en Rust avec `resvg`), share cards.
- Paddle, Amazon, Roku, Galaxy, Test Store ; 39 intégrations + file de livraison (Queues).
- `ee/` : organisations, rôles custom, OIDC, SAML, SCIM, rétention, localisation, exports signés.
- Emails : templates, journeys, résumés hebdomadaires, désinscription RFC 8058.
- CLI Rust (`clap`) : `import`, `export`, `move`, `admin reset-password`, compatible avec les archives existantes.

**Critère de sortie** : la checklist `docs/STATUS.md` est intégralement couverte, chaque ligne ayant un test Rust ou un test différentiel.

### Phase 5 — Site, docs, MCP (8 semaines, 6 pm, parallèle)

- Zola : 56 pages, blog/changelog, pages programmatiques SEO, `llms.txt`, sitemap, redirections, OpenAPI généré depuis `utoipa`, OG images.
- Pagefind (WASM, build) conservé pour la recherche ; sinon index Rust + `tantivy` (hors Workers).
- Worker `mcp` en `rmcp` (les 34+ outils), même auth OAuth.
- **Critère de sortie** : diff HTML normalisé TS↔Rust sur les 56 URLs (hors horodatage), Core Web Vitals ≥ actuels, aucune URL perdue.

### Phase 6 — Bascule et décommission (6 semaines, 6 pm)

Voir §9. **Critère de sortie** : 14 jours sans incident, aucun trafic TS, dépôt TS archivé (tag), runbooks mis à jour.

### Calendrier (7 personnes)

```
M0   M1   M2   M3   M4   M5   M6   M7   M8   M9   M10  M11  M12  M13  M14  M15
P0 ▓▓
P1    ▓▓▓▓▓▓
P2       ▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓
P3          ▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓
P4                ▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓▓
P5                         ▓▓▓▓▓▓▓▓
P6                                  ▓▓▓▓▓▓
```

Chemin critique : S1/S4 → P1 → P2 (SDK) → P4 (longue traîne) → P6. Le dashboard n'est pas sur le chemin critique de l'API, mais l'est de la décommission.

## 5. Mapping module → crate, difficulté, effort

| Module TS | Crate cible | Difficulté | pm |
|---|---|---|---:|
| `packages/core` (events, entitlements, charts purs, paywalls, funnels) | `fr-core` | Moyenne (sémantique métier à préserver) | 6 |
| `packages/db` + 46 migrations | `fr-db` | Moyenne (compat journal Drizzle) | 4 |
| `apps/server/src/routes` + `app.ts` (950 routes) | `fr-api` | Élevée (volume, edge cases) | 18 |
| `apps/server/src/stores` (6 familles) | `fr-stores` | Élevée (crypto, protocoles) | 6 |
| `integrations` + `webhooks` + deliveries | `fr-integrations` | Moyenne | 5 |
| `services/charts`, `metric-history`, `rollups` | `fr-charts` | Moyenne (SQL à porter tel quel) | 5 |
| Web billing, funnels, paywall AI, Stripe Connect | `fr-api` + `fr-core` | Élevée | 6 |
| Assistant, modèles, DO, MCP | `fr-assistant`, `fr-mcp` | Élevée (streaming, état) | 5 |
| `ee/` (SAML, SCIM, rôles, rétention) | `fr-ee` | Très élevée (SAML) | 6 |
| Dashboard React | `apps/dashboard` (Leptos) | Très élevée (volume UI) | 18 |
| Site Astro | `apps/site` (Zola) | Moyenne | 5 |
| CLI + importer | `fr-cli` | Moyenne | 4 |
| CI, build wasm, self-host, observabilité | `deploy/` | Moyenne | 5 |
| Harnais contrat + différentiel + QA | `fr-contract` | Élevée (c'est le filet) | 6 |
| Bascule, runbooks, support | — | Moyenne | 4 |
| **Total** | | | **~108** |

Fourchette d'incertitude : ±30 %. Les 3 postes les plus sous-estimés d'habitude : les 950 routes (chacune a ses cas limites), les 43 graphiques (SQL + fuseaux + devises), et l'éditeur de paywall (drag & drop).

## 6. Choix techniques Rust

| Besoin | Crate | Remarque |
|---|---|---|
| Workers | `worker` (workers-rs) | features `http`, `tokio-postgres`, `queue`, `d1` inutile |
| Self-host HTTP | `axum` + `tower` + `hyper` | même routeur `matchit` que le Worker |
| DB | `tokio-postgres`, `cornucopia`, `deadpool-postgres` (natif) | pas de `sqlx` macros (wasm) |
| Sérialisation | `serde`, `serde_json` | compatibilité de champs critique |
| Temps | `chrono` (avec `serde`), `time` si besoin | tout en UTC, ISO 8601 identique |
| Crypto | `ed25519-dalek` (signature), `p256`/`rsa` (Apple/Google), `jsonwebtoken`, `hmac`, `sha2`, `aes-gcm`, `pbkdf2`, `argon2`, `totp-rs` | PBKDF2 conservé pour ne pas invalider les hashs |
| HTTP sortant | `worker::Fetch` (wasm), `reqwest` (natif) derrière une trait | garde-fou SSRF à réimplémenter |
| Paiements | API HTTP Stripe/Paddle, webhooks HMAC | pas de SDK officiel Rust nécessaire |
| XML | `quick-xml`, `roxmltree` | Apple/Google renvoient du XML/JWS |
| Images | `resvg`, `tiny-skia`, `image`, `qrcode` | OG PNG, QR TOTP |
| MCP | `rmcp` | SDK officiel Rust |
| CLI | `clap` | binaire musl + Docker distroless |
| Tests | `insta`, `proptest`, `wiremock`, `testcontainers`, `nextest` | snapshots JSON = contrat |
| Observabilité | `tracing`, `worker::observability` | spans custom dans le dashboard CF |
| Qualité | `clippy -D warnings`, `cargo-deny`, `cargo-audit`, `cargo-fuzz` | licences MIT/Apache uniquement |

## 7. Cloudflare natif : ce qui est utilisé, ce qui change

| Produit CF | Aujourd'hui (TS) | Cible (Rust) | Statut |
|---|---|---|---|
| Workers | Hono sur workerd, `nodejs_compat` | `worker` + `http`/axum, **sans** `nodejs_compat` | Supporté |
| Assets | dashboard build + `ASSETS` | Leptos build + `ASSETS` | Supporté |
| Hyperdrive + Postgres | Postgres.js via Hyperdrive | `worker::Socket` + `tokio-postgres` | Supporté (exemple officiel) |
| Durable Objects + SQLite | `AssistantAgent` TS | `#[durable_object]` + `state.storage().sql()` | Supporté |
| WebSocket hibernation | Agents SDK | API WS `worker` à valider en S2 | Spike |
| R2 | archives d'export | `worker::Bucket` | Supporté |
| Queues | non utilisé (ticks + cron) | livraisons webhooks, exports, intégrations | Supporté (feature `queue`) |
| Cron | `* * * * *`, 60 s CPU | identique | Supporté |
| Email Sending | binding `EMAIL` | `worker::SendEmail` | Supporté (exemple officiel) |
| Workers AI / AI Gateway | binding `AI`, gateway HTTP | binding + HTTP | Supporté (`ai-image`) |
| Cache / KV | cache edge, JWKS | identique | Supporté |
| Cloudflare for SaaS | domaines custom vérifiés | identique (API HTTP) | Inchangé |
| Observabilité | logs + traces | `worker::observability` | Supporté |

Contraintes à surveiller :

- **Taille du Worker** : 3 Mo (gratuit) / 10 Mo (payant) compressé. Budget cible 6 Mo, mesure en CI, `wasm-opt -Oz`, `panic=abort`, `lto = "fat"`, `codegen-units = 1`, features par intégration.
- **CPU** : 30 s par défaut, configurable ; garder `limits.cpuMs = 60_000` pour les rollups.
- **Sous-requêtes** : 1 000 par requête ; les fan-outs d'intégrations passent par Queues.
- **Connexions Hyperdrive** : pooler côté CF ; ne pas ouvrir une connexion par requête sans `waitUntil(close)` (le pattern actuel est à reproduire).
- **Pas de tokio runtime** dans wasm : utiliser les primitives runtime-agnostiques (`futures`, `tokio::sync`), et `worker::Socket` pour le TCP.
- **Pas de threads, pas de `std::time::SystemTime`** dans wasm : `worker::Date`.

## 8. Données : compatibilité et double run

1. **Schéma inchangé.** Les 46 migrations SQL restent la seule vérité. Le migrator Rust lit `packages/db/migrations/meta/_journal.json`, applique dans l'ordre et écrit dans `drizzle.__drizzle_migrations` avec `created_at = when`, exactement comme Drizzle. Un test compare les deux migrateurs sur une base vide.
2. **Pas de migration de données.** La bascule est une bascule de code, pas de base : c'est ce qui rend le rollback possible en minutes.
3. **Écriture unique.** Pendant le double run, un seul serveur écrit par projet (flag `server_edition`), l'autre ne fait que lire et comparer. Interdiction de double écriture.
4. **Jobs.** `pg_try_advisory_lock` conservé ; un seul leader ; le cron Rust et le cron TS ne tournent jamais ensemble sur le même environnement.
5. **Tests.** PGlite (JS) disparaît. Les tests Rust utilisent un Postgres éphémère (service container en CI, `testcontainers` en local) avec un snapshot migré, comme aujourd'hui.
6. **Sauvegardes.** Répétition de restauration avant P6 ; gel des migrations 48 h autour de chaque bascule d'hôte.

## 9. Bascule (runbook)

| Étape | Action | Critère de passage | Rollback |
|---|---|---|---|
| B0 | Déployer Rust sur `api-rs.vocostar.com` (interne) | smoke tests + contrat | supprimer la route |
| B1 | Miroir lecture : le Worker TS duplique les GET vers Rust et compare | 0 diff sur 7 jours, 100 % des routes GET | couper le miroir |
| B2 | Canary SDK : projets internes + opt-in, clé API routée vers Rust | 7 jours, 0 réclamation, signatures identiques | repointer la clé |
| B3 | Bascule par projet (flag `server_edition`) | 10 % puis 50 % puis 100 % des projets actifs | flag par projet |
| B4 | `up.vocostar.com` → Worker Rust (route/ DNS) | p95 ≤ TS, erreurs ≤ TS | re-router vers TS (5 min) |
| B5 | Dashboard Rust sur `app-rs.` puis `up.vocostar.com` | specs Playwright vertes, 0 erreur console | re-router |
| B6 | Site Rust (assets) | diff HTML + sitemap + CWV | re-router |
| B7 | Décommission TS après 14 jours | aucun trafic, runbooks à jour | tag d'archive |

Règles : jamais deux bascules le même jour ; pas de migration de schéma pendant ±48 h ; un canal d'incident avec un seul décideur ; le TS reste déployable jusqu'à B7.

## 10. Tests et preuve de compatibilité

- **Contrat** : les 142 fixtures des SDK + l'OpenAPI deviennent une crate de tests (`fr-contract`). Aucune route ne merge sans fixture ou test différentiel.
- **Différentiel** : proxy d'enregistrement/rejeu (corpus nettoyé de données personnelles), normalisation ids/dates/horodatages, diff JSON structurel. 0 diff hors liste blanche (ex. `request_date`).
- **Propriétés** : machine à états des entitlements (idempotence, ordre des événements, refunds/renewals), arithmétique micros/devises, fusion d'identités.
- **Charge** : `oha`/k6, comparaison p50/p95/p99 Rust vs TS, 1 000 req/s en pointe, cold start.
- **Chaos** : timeouts Apple/Google/Stripe, notifications dupliquées/hors ordre, coupure Hyperdrive, DO évincé.
- **Sécurité** : `cargo-audit`, `cargo-deny`, `cargo-fuzz` sur les parseurs (reçus, JWS, SAML, webhooks), tests de signature et de replay.
- **E2E** : Playwright inchangé (il pilote la SPA) ; parcours iOS/Android existants pointés sur le serveur Rust ; journeys « move », « billing », « cluster » portés en scripts Rust ou conservés en TS (outillage).
- **Portes CI** : contrat 100 %, différentiel 0 diff, taille wasm < budget, clippy propre, couverture `fr-core` ≥ 90 %, `docs-drift` OpenAPI.

## 11. CI/CD et self-host

- Cargo workspace, `cargo nextest`, `clippy`, `fmt`, `cargo-deny`, `cargo-audit`, build `wasm32-unknown-unknown` + `worker-build`/`cf build`.
- Cache Actions (registry + target), builds reproductibles, `wasm-opt`, budget de taille commenté dans la PR.
- Image self-host : binaire `musl` + distroless, `docker compose up` inchangé, migrations au démarrage (ou Job), `/healthz` `/readyz`, SIGTERM drainé.
- Releases CLI multi-plateformes (linux/macOS/Windows) signées.
- SBOM + provenance ; pas de dépendance Node dans le chemin runtime (Tailwind/Zola restent des outils de build natifs).

## 12. Option de repli recommandée (à décider en fin de P2)

Si le dashboard Leptos prend du retard (c'est le risque n°1), livrer :

1. serveur + cœur + DB + CLI en Rust (déjà fait en P1/P2/P4),
2. dashboard React conservé, servi par le même Worker Rust (`ASSETS`),

et reporter la réécriture UI. On garde 80 % des gains (binaire self-host, CPU, cold start, supply chain serveur) pour ~55 % du coût. C'est un point de décision explicite, pas un échec.

## 13. Risques

| # | Risque | Prob. | Impact | Mitigation |
|---|---|---|---|---|
| 1 | Taille/compat wasm (crates non compilables, > 10 Mo) | Moyenne | Bloquant | S4 tôt, découpage en workers, features, `wasm-opt` |
| 2 | SAML/SCIM en Rust immature | Élevée | Élevé | S6, `samael`, sinon exception TS isolée |
| 3 | Éditeur de paywall / chat en Leptos | Élevée | Élevé | S5 sur les 3 écrans les plus durs, repli §12 |
| 4 | 593 routes sous-estimées | Élevée | Élevé | Inventaire généré + burndown par route, contrat par route |
| 5 | Divergence TS/Rust pendant 15 mois | Élevée | Élevé | Gel produit hors sécurité, ou budget de re-port explicite |
| 6 | Latence Hyperdrive depuis Rust | Moyenne | Moyen | S1, pool, une connexion par requête + `waitUntil` |
| 7 | Streaming IA/DO | Moyenne | Moyen | S2, repli SSE + Postgres |
| 8 | SQL des 43 graphiques | Moyenne | Moyen | port littéral + différentiel sur jeux de données |
| 9 | Recrutement Rust | Moyenne | Moyen | 6–8 semaines de ramp, pairing, pas de junior seul |
| 10 | Double écriture / incidents de bascule | Faible | Critique | écriture unique, flags par projet, rollback 5 min |
| 11 | SEO du site | Moyenne | Moyen | diff HTML + sitemap avant DNS, redirections |
| 12 | Licences de crates | Faible | Moyen | `cargo-deny` (MIT/Apache uniquement) |

## 14. Organisation

- 1 architecte/tech lead (rust + Cloudflare), 4 backend Rust, 1 frontend Rust/Leptos, 1 plateforme/CI/observabilité, 0,5 QA automation, design/produit à la demande.
- Rituels : revue de crate, ADR par décision, burndown par route/écran, démo hebdomadaire sur l'environnement shadow.
- Coût d'exploitation : la facture Cloudflare change peu (mêmes produits) ; le vrai coût est la double maintenance pendant 15 mois.

## 15. Définition de « terminé »

- [ ] 0 route TS sans équivalent Rust testé (contrat + différentiel).
- [ ] 116 tables, 46 migrations : migrateur Rust validé, alternance TS/Rust prouvée.
- [ ] SDK iOS/Android/Web officiels inchangés passent les parcours sur le serveur Rust.
- [ ] Dashboard : parité écran par écran, specs Playwright vertes, thème sombre, mobile.
- [ ] Site : 56 URLs, sitemap, CWV, `llms.txt`, OpenAPI.
- [ ] `ee/` : SSO OIDC + SAML, SCIM, rétention, exports signés.
- [ ] Self-host : `docker compose up` = binaire unique + Postgres, migrations auto.
- [ ] CLI `fullrevenue` : import/export/move compatibles avec les archives existantes.
- [ ] 14 jours de production sans incident, runbooks à jour, TS archivé.

## 16. Questions ouvertes

1. **Périmètre UI** : Rust partout (Leptos) ou serveur Rust + React conservé ? Décision en fin de P2 (§12).
2. **Postgres** : reste-t-il sur Railway, ou passe-t-on à Neon/autre pour la latence Hyperdrive ?
3. **SAML** : accepte-t-on une exception TS isolée si `samael` ne couvre pas les cas ?
4. **Gel produit** : accepte-t-on 12 à 15 mois sans nouvelle fonctionnalité (hors sécurité) ?
5. **Équipe** : qui sont les 4 backend Rust ? Recrutement ou formation interne ?
6. **Site/docs** : `fullappio/fullrevenue` (dépôt séparé) migre-t-il en même temps que `apps/site` ?