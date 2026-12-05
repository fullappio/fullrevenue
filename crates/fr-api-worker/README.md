# fr-api-worker

The Cloudflare Workers adapter for the shared [`fr-api`](../fr-api) axum router, packaged for the
full FullRevenue Cloud stack: API, Leptos dashboard assets, the D1 database (`DB`), the assistant
Durable Object, the minute cron, Workers AI, Email Sending and R2.

This is the Rust side of the cutover in [`prd/rust-migration/PRD.md`](../../prd/rust-migration/PRD.md).
`scripts/rust/deploy-cloudflare.sh` creates the D1 database, applies the schema and deploys the
Worker; the runbook is [`prd/rust-migration/DEPLOY.md`](../../prd/rust-migration/DEPLOY.md). This
crate's `wrangler.toml` is the deployable shape, with every account identifier left as a
placeholder.

## What is here

| File | Purpose |
|---|---|
| `src/lib.rs` | `app()` = `fr_api::router_with_state`; `#[worker::event(fetch)]` installs the D1 client from `DB` and calls the router with `tower_service::Service::call`. `/agents/assistant/{id}` is intercepted, authenticated and forwarded to the `ASSISTANT` Durable Object. Non-API paths fall through to the `ASSETS` binding. `#[worker::event(scheduled)]` is the cron. |
| `src/assistant_auth.rs` | The assistant route's session, ownership, same-origin and `x-fullrevenue-ai-*` rules (ported from `apps/server/src/assistant-agent.worker.ts`); the pure half is `decide`, tested natively. |
| `src/gateways.rs` | The outbound seams `fr-api` injects: `StripeHttp`, `PlayHttp`, `GoogleServiceAccount<TokenHttp>`, `AppleHttp` over `worker::Fetch`, Google's OIDC certificate set and the webhook delivery transport. |
| `src/mailer.rs` | The `EMAIL` (`send_email`) binding as `fr_api::Mailer`: the structured `send()` builder (from with display name, to, subject, text, html, Reply-To), the `Name <addr>` split, header sanitising, the `https`-only `List-Unsubscribe` headers, and the log driver when the binding is absent. The cron hands it to the scheduled data-export tick. |
| `src/archive.rs` | The `EXPORTS` R2 binding as the archive store. |
| `src/move_transport.rs` | The project move transport over `worker::Fetch`. |
| `wrangler.toml` | The full deployment: `ASSETS`, `DB` (D1), `ASSISTANT` + `new_sqlite_classes`, `EMAIL`, `EXPORTS` (R2), `AI`, the `* * * * *` cron, `[vars]`, `[limits]`, observability/traces. Placeholders only, no secrets. |
| `Cargo.toml` | `crate-type = ["cdylib"]`, worker 0.9 with `http` + `axum` + `d1`, `fr-stores` for the store clients. |

Keep this crate an adapter: every business route goes in `fr-api` so the self-host binary gets it
too.

## Bindings in `wrangler.toml`

| Binding | What it is | In this file |
|---|---|---|
| `ASSETS` | `../../apps/dashboard-rust/dist`, SPA fallback, `run_worker_first = true` | Real directory; built by `scripts/rust/build-dashboard.sh` |
| `DB` | D1 database `fullrevenue`, every table the API reads and writes | `database_id` is the all-zero placeholder; `deploy-cloudflare.sh --schema` creates the database and writes the real id into the gitignored `wrangler.deploy.toml` |
| `ASSISTANT` | `AssistantAgent` Durable Object, SQLite storage | Class + `[[migrations]] new_sqlite_classes` are real; the object is exercised by the fake chat below |
| `EMAIL` | Cloudflare Email Sending | Binding name is real; `allowed_sender_addresses` are the production senders. The sending domain must be onboarded before deploy. Local dev simulates it. |
| `EXPORTS` | R2 bucket for full-export archives | `bucket_name = "fullrevenue-exports-placeholder"` is not a real bucket |
| `AI` | Workers AI, no API key | Binding only; locally Workers AI has no simulation (`remote = true` would bill the account) |

`[vars]` has `FULLREVENUE_EDITION=cloud`, `FULLREVENUE_API_URL=https://up.vocostar.com` and
`FULLREVENUE_PUBLIC_URL=https://up.vocostar.com`. The cron is `* * * * *`. `[limits] cpu_ms =
60000` matches the TypeScript Worker's headroom. `[observability]` and `[observability.traces]`
enable logs and 100 % sampled traces.

### Secrets: never in this file

`wrangler.toml` contains **no secret**. Set them out of band, per environment:

```sh
wrangler secret put FULLREVENUE_SIGNING_KEY     # base64 Ed25519 seed (Trusted Entitlements + archive links)
wrangler secret put FULLREVENUE_ENCRYPTION_KEY  # base64 32-byte AES-256-GCM key, comma-separated for rotation
# plus the store/OAuth/AI keys the enabled features need, for example:
wrangler secret put STRIPE_SECRET_KEY
wrangler secret put AI_GATEWAY_API_KEY
```

The Worker reads them through `env.var`, exactly like `[vars]`. `.dev.vars`, `.env` and any local
connection string are gitignored. **Never commit a real D1 database id, account id, database URL,
API key or signing key** — not in `wrangler.toml`, not in a README, not in a test fixture. A
placeholder is the only thing that belongs in this repository.

## Build

Prerequisites, all already pinned by the repo: Rust 1.95 (`rust-toolchain.toml`),
`wasm32-unknown-unknown`, `worker-build` **0.9** (the version that matches worker 0.9; 0.8.7 pins
wasm-bindgen 0.2.129, while this build emits 0.2.130), `trunk`, and `wasm-opt` (binaryen) for the
dashboard.

Build in this order — the Worker uploads `apps/dashboard-rust/dist` as assets, so a stale or
unoptimized dashboard is what gets deployed:

```sh
# 1. Dashboard, from the repository root. Trunk + wasm-opt -Oz; fails if the wasm is over 25 MiB.
PATH=/tmp/opencode/binaryen/bin:$PATH scripts/rust/build-dashboard.sh

# 2. Worker, from this directory. Writes build/index_bg.wasm, build/index.js and build/worker/shim.mjs.
cd crates/fr-api-worker
worker-build --release
```

`wrangler dev` and `wrangler deploy` also run the `[build]` command (`worker-build --release`), so
step 2 is skipped only when the existing `build/worker/shim.mjs` is current. Step 1 is never
implicit: wrangler only uploads the directory, it does not build the dashboard.

### Asset limits

Cloudflare Workers static assets cap **each file at 25 MiB (26,214,400 bytes)**. An unoptimized
Leptos wasm can be far over it (a debug build in this tree was 111,956,012 bytes), and even the
release wasm benefits from binaryen; `scripts/rust/build-dashboard.sh` runs
`wasm-opt -Oz --strip-debug --strip-producers` and then tests the 25 MiB limit. Keep that check in
CI. The wasm-bindgen glue filename must stay the same (`index.html` and the JS reference the hashed
name), which is why the script overwrites the file in place.

Measured on 2026-11-30, Rust 1.95.0, `worker-build 0.9.0` (which runs `wasm-opt -Oz`):

| Artifact | Bytes | Human |
|---|---:|---|
| `apps/dashboard-rust/dist/*_bg.wasm` raw | 8,143,015 | 7.76 MiB |
| `apps/dashboard-rust/dist/*_bg.wasm` gzip -9 | 3,012,743 | 2.87 MiB |
| `build/index_bg.wasm` raw | 11,548,359 | 11.01 MiB |
| `build/index_bg.wasm` gzip -9 | 4,063,610 | 3.88 MiB |
| `build/index.js` (wasm-bindgen glue) | 34,115 | 33.3 KiB |
| `wrangler deploy --dry-run` total upload | 11,606,866 | 11,334.83 KiB / 4,028.65 KiB gzip |

The dashboard wasm is **31 % of the 25 MiB per-asset limit** (7.76 MiB raw). The Worker wasm budget
in PRD §7 is 6 MB gzip: this build is **4.06 MB, about 68 % of it** — under the paid plan's 10 MB
compressed cap but **above the free plan's 3 MB**. The dashboard wasm is a static asset, not part of
the Worker bundle, and is measured separately. `wrangler deploy --dry-run` read 37 entries (34
files, including the `.stage` build directory) and validated every binding.

Known build warning: the workspace release profile sets `strip = true`, which removes the
`target_features` custom section, so wasm-bindgen says it cannot detect enabled Wasm features. The
module still builds and runs; it only loses automatic SIMD/bulk-memory detection.

### Toolchain note (this machine)

`cargo install worker-build --version 0.9.0 --locked` fails on a host without OpenSSL headers
(`libssl-dev`) because worker-build's downloader uses `ureq` with native-tls. This spike installed
the same crate from a temporary copy with `ureq`'s `rustls` backend and
`TlsProvider::Rustls`/`RootCerts::WebPki` in `binary.rs`; nothing in the repo changed. On CI, add
`libssl-dev` (or use that patch) before installing worker-build.

## Deploy

`scripts/rust/deploy-cloudflare.sh` is the one-command path. It needs `CLOUDFLARE_API_TOKEN` and
`CLOUDFLARE_ACCOUNT_ID`; `--deploy` also needs the signing and encryption keys.

```sh
scripts/rust/deploy-cloudflare.sh --check          # what is missing, no changes
scripts/rust/deploy-cloudflare.sh --schema         # create D1, apply the schema
scripts/rust/deploy-cloudflare.sh --import         # one-time: copy the Railway Postgres into D1
scripts/rust/deploy-cloudflare.sh --deploy         # put the secrets, build and deploy the Worker
scripts/rust/deploy-cloudflare.sh --smoke <URL>    # /healthz, /auth/config and a sign-up write
```

- `--schema` creates the `fullrevenue` D1 database if it does not exist, writes its id into
  `wrangler.deploy.toml` (gitignored; the committed `wrangler.toml` keeps the placeholder) and
  applies `packages/db/migrations-sqlite/0000_init.sql` then `0001_ee.sql`.
- `--import` is the one-time data copy at cutover: `tools/d1/import.mjs` reads the Railway Postgres
  (`FULLREVENUE_DATABASE_URL`), verifies the rows and writes SQL that wrangler applies to D1. It is
  the only step that touches Postgres.

### `cf` vs `wrangler`

| Tool | This crate | Notes |
|---|---|---|
| `wrangler` | Runs `wrangler.toml`: `wrangler dev`, `wrangler deploy`, `wrangler secret`, `wrangler d1`, `wrangler r2` | Wrangler 4.169.1 was used for the local runs. It reads this file directly. |
| `cf` | **Cannot drive this crate today**: `cf dev` forwards to an installed `@cloudflare/vite-plugin`, `wrangler`, `cloudflare-py-dev-server` or `cloudflare-rs-dev-server`; `cloudflare-rs-dev-server` is not on crates.io | `cf` deploys the TypeScript Worker from `apps/server/cloudflare.config.ts`. Do not point `cf` and `wrangler` at the same Worker name during the transition. |

### 1. Fill the placeholders

Only after the resources exist, and only in the deploy environment (never committed):

1. **D1**: `deploy-cloudflare.sh --schema` creates the database and writes the deploy config.
2. **R2**: `wrangler r2 bucket create fullrevenue-exports`, then set `bucket_name`.
3. **Email**: onboard `vocostar.com`, then keep or adjust `allowed_sender_addresses`.
4. **Worker name**: `fullrevenue` keeps the Rust Worker as a shadow next to the TypeScript
   `fullrevenue`. A final cutover either switches the custom domains to this Worker or renames this
   Worker to `fullrevenue` and applies the DO migration to the existing object.
5. **Vars**: keep `FULLREVENUE_API_URL` / `FULLREVENUE_PUBLIC_URL` on the public origins.

### 2. Validate without an account

`--dry-run` bundles the Worker and validates the config but uploads nothing:

```sh
cd crates/fr-api-worker
wrangler deploy --dry-run --outdir /tmp/opencode/fr-worker-dry-run
```

This is the check to run on every config change. It also catches an over-limit asset and a missing
`main` shim before a real deploy.

### 3. Deploy

```sh
scripts/rust/deploy-cloudflare.sh --deploy
scripts/rust/deploy-cloudflare.sh --smoke https://<worker host>
```

Then check by hand: `/login` (SPA), `POST /auth/login`, one v2 read, and
`/agents/assistant/demo/chat` only if `FULLREVENUE_ASSISTANT_FAKE` is deliberately on (it must stay
off in production). `curl "<origin>/__scheduled?cron=*+*+*+*+*"` works with wrangler dev only;
Cloud uses the real cron trigger.

Rollback: `wrangler rollback` restores the previous Worker version; if the cutover moved domains,
move them back to the TypeScript Worker. The database is unchanged by a Worker rollback.

## Run locally

`cf dev` cannot drive this crate (see the table above); `wrangler` is the local runner. The spike
used wrangler 4.169.1 installed **outside the repo** in `/tmp/opencode/wrangler-run` so no Node
dependency enters the runtime path.

### 1. A local D1 database

`wrangler dev --local` simulates D1 on disk under `--persist-to`. Apply the schema to that local
copy once, with the same folder the Worker will use:

```sh
cd crates/fr-api-worker
for file in ../../packages/db/migrations-sqlite/0000_init.sql \
            ../../packages/db/migrations-sqlite/0001_ee.sql; do
  /tmp/opencode/wrangler-run/node_modules/.bin/wrangler d1 execute fullrevenue \
    --local --persist-to /tmp/opencode/fr-worker-state --file "$file"
done
```

This is a throwaway local database. Never use production data here.

### 2. Start the Worker

```sh
cd crates/fr-api-worker
/tmp/opencode/wrangler-run/node_modules/.bin/wrangler dev \
  --port 8799 --ip 127.0.0.1 --local \
  --persist-to /tmp/opencode/fr-worker-state \
  --test-scheduled \
  --var FULLREVENUE_ASSISTANT_FAKE:1
```

`wrangler dev` re-runs `worker-build --release` first, then starts workerd with the local D1
binding. `--persist-to` keeps the local D1 database and the Durable Object's storage across
restarts; `--test-scheduled` enables `/__scheduled`. `FULLREVENUE_ASSISTANT_FAKE=1` is the local-only demo
transport: it skips the session/ownership checks and the model call, so **never set it on a
deployed Worker**.

### 3. Create an account

With the Worker running, sign up through the API:

```sh
curl -s -X POST http://127.0.0.1:8799/auth/signup -H 'content-type: application/json' \
  -d '{"email":"dev@fullrevenue.test","password":"dev-password-1","name":"Dev"}'
```

### 4. Smoke it

With the account from step 3 and the fake assistant:

```sh
BASE=http://127.0.0.1:8799

curl -s "$BASE/v1/health"                          # {"status":"ok"}
curl -s -o /dev/null -w '%{http_code}\n' "$BASE/login"   # 200, the SPA's index.html

curl -s -c /tmp/opencode/rd.cookies -X POST "$BASE/auth/login" \
  -H 'content-type: application/json' \
  -d '{"email":"dev@fullrevenue.test","password":"dev-password-1"}'
curl -s -b /tmp/opencode/rd.cookies "$BASE/auth/me"
curl -s -b /tmp/opencode/rd.cookies "$BASE/v2/projects/<project id>/products?limit=2"

curl -sN -X POST "$BASE/agents/assistant/demo/chat" \
  -H 'content-type: application/json' -d '{"message":"how is MRR?"}'
curl -s "$BASE/__scheduled?cron=*+*+*+*+*"          # 200, runs the delivery tick
```

The project id comes from `GET /auth/me`, or from the local database:

```sh
/tmp/opencode/wrangler-run/node_modules/.bin/wrangler d1 execute fullrevenue --local \
  --persist-to /tmp/opencode/fr-worker-state --command "select id from projects limit 1"
```

### 5. `/login` parity against React

The React dashboard is the baseline. Start its e2e server (the TypeScript server, which seeds its
own throwaway database on startup) on 5299 with the enterprise extension loaded. Then compare pixels
through the visual-parity harness:

```sh
cd apps/dashboard
FULLREVENUE_EE_DEV=true \
E2E_DATABASE_URL='<a throwaway database for the TypeScript server>' PORT=5299 \
  ../../node_modules/.bin/tsx e2e/server.ts

cd ../..
node tools/visual-parity/run.mjs \
  --a http://127.0.0.1:5299 --b http://127.0.0.1:8799 \
  --viewports 1440x1000 --only login
```

The harness logs in only when a route needs it; `/login` is the unauthenticated page, so it
compares the two servers' HTML/CSS/wasm rendering directly. A non-zero diff means the Leptos route
or its CSS drifted from React. The React baseline must load the enterprise extension
(`FULLREVENUE_EE_DEV=true`) so both sides show the SSO button; without it, `/login` differs by
**1.9806 %** (the Leptos page's "CONTINUE WITH SSO" button has no counterpart). With the same
feature set the diff is **0.0000 %**:

| Comparison | Diff | Result |
|---|---:|---|
| `/login` 1440×1000, React (EE) vs Worker | 0.0000 % | PASS |
| `/login` 390×844, React (EE) vs Worker | 0.0000 % | PASS |
| `/login` 1440×1000, React (no EE) vs Worker | 1.9806 % | expected: missing SSO button baseline |

## State, sealed credentials and the tick

`state_for` builds one `fr_api::AppState` per isolate with
[`AppState::from_vars`](../fr-api/src/state.rs), the same constructor the self-host binary uses:
edition (`FULLREVENUE_EDITION`), sign-up policy, public API/pay URLs, the paywall model, Stripe
Connect keys, the enterprise extension (Cloud / licence / `FULLREVENUE_EE_DEV`), and
`FULLREVENUE_SIGNING_KEY` / `FULLREVENUE_ENCRYPTION_KEY`. Secrets are read with `env.var`, which
returns both `[vars]` and `wrangler secret` values. The isolate keeps the state in a `OnceCell`, so
the response signer's intermediate Ed25519 key is minted once, not per request.

Store credentials are sealed in `apps.secrets`; `fr-api`'s `store_secrets` opens them in memory for
the request that needs them (Apple `.p8`/shared secret, Play service account, Stripe keys and
Connect account, Paddle/Roku/Galaxy keys). A sealed value this server cannot open is a 500 for a
Stripe webhook (so Stripe retries) and reads as "no key" for Apple/Google notifications (so they
keep flowing) — the TypeScript's `withStoreSecrets` / `withStoreSecretsOrNone` asymmetry. The
archive export/import passphrase keys use the same key ring.

The `#[worker::event(scheduled)]` handler is the minute cron: webhook and integration deliveries,
scheduled data exports, the billing ticks, project moves and, once an hour, pruning attempt logs
older than 30 days. Every step reads and writes D1. A write that may queue deliveries (`deps.kick`)
also sends them right after the response, through `ctx.wait_until`.

## Assistant Durable Object

The object lives in [`fr-assistant`](../fr-assistant/README.md): a Rust `#[durable_object]` with
SQLite storage (`ctx.storage.sql`) and WebSocket hibernation. This Worker binds and mounts it:

```toml
[[durable_objects.bindings]]
name = "ASSISTANT"
class_name = "AssistantAgent"

[[migrations]]
tag = "v1"
new_sqlite_classes = ["AssistantAgent"]
```

```rust
#[cfg(target_arch = "wasm32")]
pub use fr_assistant::AssistantAgent;
```

The route is handled in the `#[event(fetch)]` entrypoint, **not** in `app_with_state`:

```text
/agents/assistant/{id}/messages   POST / GET   -> Durable Object stub (same request)
/agents/assistant/{id}            Upgrade      -> Durable Object stub (101 + webSocket)
/agents/assistant/{id}/chat       POST         -> SSE turn (fake transport locally)
```

`Stub::fetch_with_request` awaits a `JsFuture`, which is `!Send`; axum's `Handler` requires `Send`,
so the route cannot live in the shared router. The entrypoint forwards the request untouched (URL,
headers, body) and converts the `worker::Response` back into `http::Response<axum::body::Body>`.
`http::Response` carries the accepted WebSocket in its extensions, and the event macro reattaches it
to the outgoing 101.

### Authentication and ownership

`src/assistant_auth.rs` ports `routeAssistantAgent` from
`apps/server/src/assistant-agent.worker.ts`; the Durable Object itself never decides who may talk
to it. Before forwarding, the Worker answers (same status and `{object,type,message}` body as the
TypeScript):

| Check | Answer |
|---|---|
| the id is `aic` + letters/digits | `404` `type: resource_missing`, "Not found." |
| `Origin` present and its host is not this request's host (including `null` and malformed) | the same `404` |
| `Sec-Fetch-Site: cross-site` or `same-site` | the same `404` |
| no unexpired `fr_session` cookie (a secret API key is refused: the TypeScript only reads the cookie) | `401` `type: authentication_error`, "Sign in to use FullRevenue AI." |
| `ai_conversations` has no row for this id + user with `runtime = 'durable_object'`, or the membership is gone | `404` `type: resource_missing`, "Conversation not found." |
| the organization deprovisioned the user (`404`), or enforces SSO for a password session (`403`) | the enterprise extension's answer (`fr_api::assistant::project_access_denial`) |
| otherwise | forward |

On the authenticated path the Worker strips **every** `x-fullrevenue-ai-*` header the browser sent
and sets the seven the object reads from one joined query (`ai_conversations` + `memberships` +
`users` + `projects`, `fr_db::assistant::conversation_access`): user, project, role, access, user
name/email and project name. Header values are stripped of control characters and capped at 200
bytes (the object's own limit). The browser can therefore never choose its user or project.

A failed session or conversation lookup (database unreachable) answers a JSON `500`
`type: server_error` and logs the cause; nothing is forwarded. That body is a deliberate divergence
from the TypeScript (Hono's default `500` is plain text); 401/403/404 match it exactly.

`FULLREVENUE_ASSISTANT_FAKE=1` (local `wrangler dev` only) skips every check and sets no owner
headers, so the object falls back to `Owner::local` and the demo works with no session and no
database. A deployed Worker must never set it; the same variable already switches the object's
model to the demo transport. Without the variable, a failed D1 lookup answers `500`, not a local
owner.

### Known gaps in the assistant route

1. **OAuth access tokens.** The TypeScript route accepts only the `fr_session` cookie; an
   `Authorization: Bearer` (OAuth) token that the dashboard's API accepts elsewhere is not a
   principal here.
2. **The conversation row comes first.** `/agents/assistant/{id}` routes only when
   `ai_conversations` in D1 has a `runtime = 'durable_object'` row for the id and user; the Durable
   Object only owns one conversation's rows.
3. **Stale owner fields in the object.** The object stores the owner headers on the first request;
   a later role or `projects.ai_access` change reaches it only through a new object.
4. **Origin rules are the TypeScript's.** `Origin` is compared on host only (not scheme), and a
   request with no `Origin` (curl, non-browser client) passes; `Sec-Fetch-Site: same-site` is
   refused, `same-origin` and `none` pass. No CSRF token is involved, same as today.
5. **The enterprise check needs the Worker's vars.** `EeConfig::from_env` reads
   `FULLREVENUE_BILLING_PLANS` / `FULLREVENUE_LICENSE_KEY` through `env.var`; the rest of the Worker
   adapter does not load the extension into `AppState` yet, so `/v2/organizations` is still absent
   on Cloud.
6. **No audit log** for assistant-originated writes.

## Tests

```sh
cargo test -p fr-api-worker                 # native: shared routes, /healthz,
                                            #         assistant_auth::decide and the header rules
cargo test --workspace                      # the crate is a normal member; no exclude needed
cargo clippy -p fr-api-worker --all-targets -- -D warnings
cargo check -p fr-api-worker --target wasm32-unknown-unknown
```

The native tests run the router through `tower_service::Service`, which is the same call the fetch
entrypoint makes; they do not need workerd. The `assistant_auth` tests take rows (`SessionUser`,
`fr_db::assistant::ConversationAccessRow`) and cover: same-host origin, default-port stripping,
subdomain/`null`/malformed origins, non-default ports, `Sec-Fetch-Site` values, no/expired session,
missing/foreign/`postgres`-runtime conversations, the enterprise 403 and 404, the allow headers, the
strip-and-replace rule, control characters and the 200-byte cap, and the `aic…` id shape. The
native tests have no D1 binding: the SQL itself is proved by the `fr-api` suites on SQLite (the same
statements D1 runs), and the workerd smoke proves the binding.

The wasm-only `#[event(fetch)]` and `authorize` are compiled by the `wasm32` check, never by
`cargo test`.

## workers-rs 0.9: D1, DO, email

What the spike verified from the actual 0.9.0 source and this build:

- **D1**: the `d1` feature gives `Env::d1(name)` and `D1Database`. `fr_db::Client::from_env(env,
  "DB")` wraps the binding and `fr_db::install_d1` makes it the client every `fr_db::connect` hands
  out on this isolate. D1 has no interactive transactions: a write that must be atomic is one
  `batch`.
- **Durable Objects**: `#[worker::durable_object]` and `state.storage().sql()` are present in 0.9
  (SQLite storage). WebSocket hibernation is exercised by `fr-assistant`; no blocking gap found.
- **Email**: `worker::EmailMessage`/`SendEmail` and the `EMAIL` binding are present in 0.9
  (`worker::email`). `src/mailer.rs` sends through the structured builder; nothing in `fr-api` has
  been deployed with it yet, so the first real send is at cutover.
- **Workers AI**: `worker::Ai` is present; `fr-assistant`'s `WorkersAiTransport` uses
  `Ai::run_bytes`. It is only reached by the real assistant, not by the fake smoke.
- **R2**: `src/archive.rs` is the `EXPORTS` archive store. The scheduled data-export tick still
  keeps email files in the database's `archive_blobs` table.
- **Queues**: behind the `queue` feature, as the PRD says.

Points to watch for the API Worker:

1. `strip = true` (above) disables wasm-bindgen's feature detection; decide the release profile
   before the API Worker lands.
2. `worker-build` and worker must share the major version (0.9 here). Pin `worker-build = 0.9.0` in
   CI; a newer worker-build that downloads its own wasm-bindgen/esbuild will need network access on
   the first run.
3. `cf dev` has no Rust dev-server implementation in this CLI yet; until
   `cloudflare-rs-dev-server` ships, wrangler is the local runner. Deployment remains `cf` for the
   TypeScript Worker.
4. The D1 client is installed once per isolate and handed out per request. Streaming handlers
   that spawn background work must keep that work alive with `Context::wait_until`.

## Packaging gaps

These are deliberately still placeholders:

- **R2 `EXPORTS`**: the bucket name is fake. Create the bucket and set `bucket_name` before deploy;
  locally wrangler simulates it on disk.
- **Workers AI `AI`**: the binding is real at deploy time (account-level, no id), but it has no
  local simulation. Local dev must use the fake assistant or `remote = true` (billed). The paywall
  "Generate with AI" route is not ported to Rust yet, so the binding is currently used only by the
  assistant's real transport.
- **Email `EMAIL`**: the binding and sender allow-list are configured and `src/mailer.rs` sends
  through them; the sending domain must be onboarded before deploy, and a Worker without the
  binding falls back to the log driver (the email is printed, not sent).
- **No routes or account ids**: `fullrevenue` has no custom domain and workers.dev is the only
  reachable host after a deploy; add domains at cutover.