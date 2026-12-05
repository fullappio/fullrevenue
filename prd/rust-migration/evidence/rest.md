# Evidence: rest (OPEN.md rows 24, 25, 2 and the Worker half of row 9)

Branch `t3/port-ai-onboarding-assistant`, based on `rust-migration` at `d036b703`. Each item is a
port of the TypeScript in `apps/server` (the AI routes, `services/customer-counts.ts`,
`services/journeys.ts` with `mail/journeys.ts`, and the assistant's Durable Object). No schema file
was added: every table these jobs use (`customer_counts`, `journey_sends`, `users.time_zone`) is
already in `packages/db/migrations-sqlite/0000_init.sql`. The tests make no live calls.

Gates (run once at the end, then the fixes they asked for):

| Gate | Result |
|---|---|
| `cargo fmt --all --check` | clean |
| `cargo clippy -j 8 --workspace --all-targets -- -D warnings` | clean |
| `cargo test -j 8 --workspace` | 2,053 passed, 0 failed, 2 ignored (before the time zone change below); after it, `cargo test -p fr-api --lib journeys` 29 passed and clippy over all targets clean again |
| `cargo check -p fr-api-worker -p fr-api -p fr-db --target wasm32-unknown-unknown` | clean |
| `worker-build --release`, `gzip -9 -n` of `index_bg.wasm` | **9,508,010 bytes** (budget 10,485,760); raw 27,216,751 |

## Row 24: paywall and funnel AI generation: closed

| Part | Rust |
|---|---|
| The designer (`paywall-designer.ts`: prompt, schema, normalisation, compile, checks, run loop) | `crates/fr-paywalls/src/designer/{prompt,schema,normalize,compile,check,color,run}.rs`; `run_designer` at `run.rs:539` |
| Providers (`paywallModelFromEnv`): AI Gateway, OpenAI, Anthropic, and Workers AI when no key is set | `crates/fr-api/src/paywall_ai.rs` (`PaywallAiConfig::from_env` :143, the Workers AI model :601) |
| `POST …/paywalls/generate` | `crates/fr-api/src/paywalls_write.rs:2150`; package facts from `fr-db/src/paywalls.rs:298` |
| `GET …/funnels/ai`, `POST …/funnels/generate` | `crates/fr-api/src/funnels.rs:1488`, `:1524`; prompt and coercion in `crates/fr-api/src/funnel_ai.rs` |
| Native HTTP seam | `crates/fr-api-node/src/gateways.rs:568` (`AiReqwest`) |
| Worker: the `AI` binding when no provider key is set | `crates/fr-api-worker/src/ai.rs` (`WorkerAi`, `attach` :69), called from `state_for` |

Tests: `crates/fr-paywalls/tests/designer.rs` (13), unit tests in `designer/` and
`paywall_ai.rs` (8), `funnel_ai.rs` (1), and the generate cases in `crates/fr-api/tests/paywalls_write.rs`.

Deviations: the gateway is called on its OpenAI-compatible `/chat/completions` endpoint; the
copy check does not strip accents with NFKD before matching; the price formatter is an
approximation of `Intl.NumberFormat` (symbol, grouping, two decimals); the designer returns its
steps in the result instead of calling a progress callback.

## Row 25: background customer counts and the tick job: closed

| Part | Rust |
|---|---|
| Stored counts (`customer_counts` rows, lease, cursor, partial accumulator) | `crates/fr-db/src/customer_counts.rs` |
| `storedCount`: inline at or under 5,000 customers, otherwise a pending row the tick fills; a fresh row is reused for 10 minutes, kept 7 days | `crates/fr-api/src/customer_counts.rs:80` |
| The four count kinds: customer list summary, audience preview, Refund Control policies, win-back preview | `customers.rs:979`, `audiences.rs:639`, `lifecycle.rs:1510` (refund policies), `lifecycle.rs:3364` (win-back) |
| The tick job (`runCountJobs`): pages of 1,000 under a 2-minute lease, 15 s per tick, progress saved after each page, a failure retried in an hour | `customer_counts.rs:446`, called from `tick.rs` (`count_pages` in the report) |
| Payment recovery reads a missing email from Stripe through the gateway seam | `lifecycle_public.rs:352` (`stripe_customer_email`, shared with the public route), used at `lifecycle.rs:2629` |

Tests: `crates/fr-api/tests/audiences.rs` `background_counts_above_the_inline_limit` (a project
over the limit answers "counting", the tick advances one page per run, and the finished stats
and list summary equal the inline ones); `customer_counts.rs` unit tests (2);
`lifecycle_public_tests.rs` `stripe_customer_email_reads_the_stripe_customer`.

Deviations: in stored mode the win-back preview's sample is the first 10 candidates found, not a
sample from the finished count. A route's response marks the count with `is_counting`/`counted_at`
(the list summary with `is_approximate`) as in the TypeScript.

## Row 2: onboarding journeys and the tick job: closed

| Part | Rust |
|---|---|
| Data (`candidates`, the facts query, `claim_send`/`release_send`, revenue, imported customers) | `crates/fr-db/src/journeys.rs` |
| Rules (`due`, `pickStep`, `inWindow`, `localTime`, priority order, 44-hour gap, 3 a week) | `crates/fr-api/src/journeys/mod.rs` (`local_time` :332, `pick_step` :356) |
| Sender: `FullRevenue <no-reply@{host of FULLREVENUE_PUBLIC_URL minus its first label}>` | `journeys/mod.rs:742` (`journey_from`) |
| The tick pass (Cloud only, `FULLREVENUE_JOURNEYS=on`, every 5 minutes, 25 emails and 15 s per run) | `journeys/mod.rs:780` (`run_journeys`), `:919` (`run_due_journeys`), called from `tick.rs` (`journeys_sent`) |
| The 11 emails (`mail/journeys.ts`) | `crates/fr-api/src/journeys/mail.rs` (`journey_email` :985) |
| Time zones | `crates/fr-api/src/journeys/tz.rs` + generated `zones.rs` (`scripts/rust/gen-time-zones.sh`) |

Tests: `crates/fr-api/src/journeys/tests.rs` (25: every `pickStep` case from the TypeScript
tests, the local time checks, sender and exclusion, the template checks, and DB passes that send
the welcome once, skip excluded addresses, give a step back when the send fails and tell a
converted trial from an app that already sold); `tz.rs` (4).

Time zones, compact: the TypeScript only asks "what hour and weekday is it there now", so each
zone keeps its current POSIX rule (`EST5EDT,M3.2.0,M11.1.0`), taken from the last line of each
compiled TZif file, with the old names from `tzdata.zi` links (597 names, tzdata 2026f), and
`tz.rs` evaluates it (`Mm.w.d`, `Jn`, `n`, times past 24 h, Dublin's negative DST). Size,
measured with a release wasm32 probe built with the Worker's profile: **+35 KB raw, +15 KB gzip**.
`chrono-tz` 0.10 (no default features), tried first, cost +896 KB raw and +125 KB gzip and was
removed. Regenerate the table when tzdata changes a rule.

Deviations: the email is sent from `no-reply@` with no reply-to, so "reply to this email" lines
point to GitHub issues instead; picture, video and screenshot blocks are left out and the logo is
text; docs links go to the `.md` pages on GitHub and `llms.txt` to its raw GitHub URL; "the
RevenueDot SDK" reads "the SDK"; country names come from the charts table; money uses the
designer's formatter.

## Row 9, Worker half: the assistant Durable Object's tools: closed

| Part | Rust |
|---|---|
| A factory the Worker installs once per isolate | `crates/fr-assistant/src/agent.rs:84` (`set_tool_backend`, `ToolBackend`), `crates/fr-api-worker/src/lib.rs:184` (`#[event(start)]`) |
| The same in-process executor as the self-host chat: `HttpToolExecutor` over the Worker's own router, with the in-process header and the `AssistantActor` audit extension, and the `api_tools()` catalog | `crates/fr-api/src/v2/assistant.rs:1558` (`in_process_tools`), `crates/fr-api/src/lib.rs:157` (`assistant_tool_backend`) |
| `run_chat` uses it; the demo keeps `DemoExecutor`; a local owner (no Worker headers) gets no tools | `agent.rs:158` (`tool_backend`) |
| `/approve` runs the approved call at once | the route sends the decision into the turn, which claims it and runs the call through the executor before the model continues (`chat.rs` approvals, `turn.rs` step 2) |

Tests: the chat and turn tests in `fr-assistant` already cover approve → run once → answer, replay
refused, deny never runs, with an injected executor; the DO wiring itself needs workerd and has
no test here (as the module doc says for the rest of the Durable Object).

## Notes for later agents

- `customer_counts` and `journeys` run from the maintenance tick in both schedulers; their report
  fields are `count_pages` and `journeys_sent`.
- `AppState::with_count_inline_limit` lowers the 5,000-customer threshold for tests.
- The Durable Object's in-process header secret is per isolate; the DO builds and checks it in the
  same isolate, so no secret crosses an isolate boundary.
