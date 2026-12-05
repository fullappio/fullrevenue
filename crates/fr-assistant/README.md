# fr-assistant

FullRevenue AI on Rust: the Cloudflare Durable Object **and** the model/turn loop behind it.
Spike **S2** of [`prd/rust-migration/PRD.md`](../../prd/rust-migration/PRD.md) (decision **AD-5**)
proved SQLite storage and WebSocket hibernation; this crate now runs real turns inside the object,
persists usage and approvals, and streams the AI SDK event frames the dashboard reads.

Ported from `apps/server/src/services/assistant/{access,agent,limits,models,tools,store}.ts`,
`apps/server/src/services/ai-gateway.ts` and the `/v2/projects/{id}/ai` routes (product spec:
`prd/ai-assistant/PRD.md`).

## What is here

| File | Purpose |
|---|---|
| `src/agent.rs` | **wasm32 only.** `#[durable_object(websocket)] AssistantAgent`: the HTTP routes, the WebSocket handler, `SqliteStore` over `ctx.storage.sql`, owner resolution, the runtime transport switch. |
| `src/chat.rs` | The pipeline shared by `/chat`, `/approve` and the socket: caps, approval claims, persistence, `run_turn`, usage. |
| `src/store.rs` | `AssistantStore` (the storage contract), `Owner`, `PendingApproval`, `ApprovalStatus`, `MemoryStore`. |
| `src/sql.rs` | Every SQLite statement, binding builder and row decoder. Tested natively. |
| `src/access.rs` | `access.ts`: project AI setting + role → read/write, and the filtered tool list. |
| `src/turn.rs` | `run_turn`: at most 8 model steps, tool calls/results, approvals, stop, errors, usage, new transcript messages. |
| `src/providers.rs` | Model choice (`FULLREVENUE_ASSISTANT_MODEL`, provider keys), request bodies for Gateway/OpenAI, Anthropic, Workers AI. |
| `src/prompt.rs` | System prompt, first name, title. |
| `src/history.rs` | `ChatMessage`, the 60-turn window, orphan/incomplete tool-call pruning. |
| `src/caps.rs` | `limits.ts` as pure arithmetic: per minute, and daily turns/tokens per person, project and server. |
| `src/sse.rs`, `src/dialect.rs` | Byte-safe SSE decoder and the three provider dialects. |
| `src/tools.rs` | `ToolSpec`, `ToolExecutor`, approval ids, `compactResult` (redaction, dates, cuts). |
| `src/http_tools.rs` | `HttpToolExecutor` + `api_tools()`: the 33 real tools over REST API v2, `reqwest` (host) / `worker::Fetch` (wasm) / `FakeApi` (tests), project-scoped and compacted. |
| `src/wire.rs` | `TurnEvent` → AI SDK 7 UI chunks (`text-delta`, tool cards, approvals, `finish`, `error`) + SSE. |
| `src/transport.rs` | `ModelTransport`, error mapping, `ScriptedTransport`. |
| `src/native.rs` / `src/worker_transport.rs` | `reqwest` (host) / `worker::Fetch` + `AI` (wasm). |
| `src/fake.rs` | `DemoTransport`, `DemoExecutor`, `demo_tools`: the no-model path behind `FULLREVENUE_ASSISTANT_FAKE=1`. |
| `src/model.rs`, `src/protocol.rs` | Wire types (messages, `ready`/`message`/`pong`, `chat`/`approve` frames) and route matching. |

## What the Durable Object serves

Mounted by the Worker at `/agents/assistant/{id}`; the object keeps the original URL and matches
the suffix, so every route works at its root in a test harness.

| Request | Response |
|---|---|
| `POST …/chat` `{"message":"how is MRR?","model?":"…","toolApprovals?":[…]}` | AI SDK UI message stream over SSE: `data: {"type":"text-delta",…}` … `data: [DONE]` |
| `POST …/approve` `{"approvalId":"appr_call_1","approved":true,"reason?":"…"}` | the continuation, as the same SSE stream |
| `GET …/usage` | `{day, user, project, server, minute, caps}` |
| `GET …/approvals?status=pending` | the cards (`pending`, `approved`, `denied`, `all`; default `pending`) |
| `POST …/messages` `{"role":"user","content":"hi"}` | `201` and the stored row (also appended to the model transcript) |
| `GET …/messages?limit=50` | `{object, messages, count, limit}` |
| any `…` with `Upgrade: websocket` | `101`; `ready` with the history, then `chat`/`approve` frames stream UI chunks |
| anything else | `404` with `{"error": …}` |

The HTTP chat route **buffers** the turn: it collects the events and returns them as one SSE body.
The live path is the WebSocket, which sends each `UiChunk` as one JSON text frame as the model
streams. The SSE body is byte-for-byte what `wire::encode_events` produces, headers included.

### WebSocket frames

Server → client, during a turn (one JSON object per frame, exactly `wire::UiChunk`):

```json
{"type":"start","messageId":"msg_1764504000000_1"}
{"type":"start-step"}
{"type":"text-start","id":"text-0"}
{"type":"text-delta","id":"text-0","delta":"MRR is "}
{"type":"tool-input-start","toolCallId":"call_1_grant_customer_entitlement","toolName":"grant-customer-entitlement"}
{"type":"tool-input-delta","toolCallId":"call_1_grant_customer_entitlement","inputTextDelta":"{\"customer_id\":\"alex\",…}"}
{"type":"tool-input-available","toolCallId":"call_1_grant_customer_entitlement","toolName":"grant-customer-entitlement","input":{…}}
{"type":"tool-approval-request","approvalId":"appr_call_1_grant_customer_entitlement","toolCallId":"call_1_grant_customer_entitlement"}
{"type":"finish-step"}
{"type":"finish","finishReason":"tool-calls"}
```

Client → server accepts:

- `{"type":"chat","message":"…","model?":"…","toolApprovals?":[…]}`;
- `{"type":"approve","approvalId":"…","approved":true,"reason?":"…"}`;
- the old `{"type":"message","content":"…"}` and a bare text frame (both are chat questions);
- `{"type":"ping"}` → `{"type":"pong"}`.

No `ServerEvent::Message` is broadcast during a turn: the AI SDK client owns its optimistic user
message and the stream owns the answer. The user row is still stored, so a reconnect's `ready`
history has it. The old append-only `message` broadcast remains for `POST /messages`.

## SQLite tables

All created with `IF NOT EXISTS` on object start (`sql::SCHEMA`). There is no schema-version table
yet (listed as a gap).

| Table | Row |
|---|---|
| `messages` | the chat the browser shows: `id`, `role` (user/assistant/system), `content`, `created_at` |
| `transcript` | the conversation the model reads: `seq`, `role` (user/assistant/tool), `text`, `tool_calls` JSON, `tool_call_id`, `tool_name`, `is_error`, `created_at` |
| `owner` | one row (`id = 1`): `user_id`, `project_id`, user name/email, `role`, `access`, project name; **first writer wins** |
| `ai_usage` | `(day, key)` → `turns`, `tokens`; keys are `user:<id>`, `project:<id>`, `server` |
| `ai_minute_usage` | `(minute, key)` → `turns`; the 20-a-minute limiter, keyed by the person |
| `approvals` | `approval_id` PK, `tool_call_id` UNIQUE, `tool_name`, `input` JSON, `status`, `reason`, `created_at`, `decided_at` |

Usage is written as an absolute snapshot after every turn (`ai_usage` upsert), which is safe because
the Durable Object serialises its events. A refused turn leaves the daily rows untouched but still
counts in `ai_minute_usage`, exactly like the TypeScript's `startTurn` (minute first, daily second).
Tokens are stored as one total per day/subject (the caps only need the sum; the TypeScript keeps
input/output separately for its dashboard).

## Approvals

1. The model asks for a write; `run_turn` emits `tool-approval-request` and stops **without
   running it**. `chat` stores one `approvals` row per pending call (`tool_call_id` UNIQUE, so a
   retried turn cannot duplicate a card) and returns `TurnStatus::AwaitingApproval`.
2. `POST /approve` (or the socket's `approve` frame) reads the row and claims it with
   `UPDATE … SET status = ? WHERE approval_id = ? AND status = 'pending' RETURNING approval_id`.
   A replay updates zero rows and answers `409` (or an error chunk): the claim is the Rust
   equivalent of `ai_tool_runs`.
3. The claimed decision is passed to `run_turn` as `Approval { call, decision }`, which emits the
   card's events, runs the tool **once** (approved) or appends `execution-denied` (denied), and
   calls the model with the tool result. Every new assistant/tool message is persisted.

What is **not** here: the HMAC signature over (approval id, tool call id, tool name, input). A
browser that can call the DO could answer a card with any input it names; the Worker route's
session check and the signature are the gaps (see below).

## Model and transports

`assistant_model_from_env` keeps the TypeScript precedence: `AI_GATEWAY_API_KEY` (GPT-6 Luna via
the Vercel AI Gateway, medium reasoning) → `ANTHROPIC_API_KEY` (Claude Opus 5.5) →
`OPENAI_API_KEY` (GPT-6 Astra) → the Workers AI binding (`@cf/moonshotai/kimi-k2.6`).
`FULLREVENUE_ASSISTANT_MODEL` overrides the id; `FULLREVENUE_ASSISTANT_CAPS` takes the same
camelCase JSON as the TypeScript.

`FULLREVENUE_ASSISTANT_FAKE=1` replaces the model with `DemoTransport`, offers `demo_tools`
(`get-metrics`, `get-customer`, `grant-customer-entitlement`) and runs them with `DemoExecutor`:
the whole question → tool → approval → result → answer flow works in `wrangler dev` with no key
and no network.

## Real tools

`http_tools::api_tools()` returns the production catalog: 22 reads and 11 writes. The reads cover
metrics, charts, customers (search, detail with subscriptions and purchases, events), catalog
(apps, products, entitlements, offerings), audiences, experiments and results, webhook
integrations and deliveries, setup health, import status and exports, ads, attribution and
benchmarks. The writes — grant/revoke an entitlement, create products (single and bulk import),
attach products to an entitlement or package, set the current offering, start/pause an
experiment, retry/replay webhook deliveries — are `ToolSpec::write`, so `run_turn` stops at an
approval card first.

`HttpToolExecutor` sends the same method, path, query and JSON body as
`apps/server/src/services/assistant/tools.ts`. Every path starts with
`/v2/projects/{percent-encoded project}` and every model-supplied id is encoded as one segment.
Auth comes from `FULLREVENUE_API_KEY` (`Authorization: Bearer`) or
`FULLREVENUE_SESSION_COOKIE` (`Cookie: fr_session=…`); `FULLREVENUE_API_URL` selects the server.
Results go through `tools::compact_result` (redaction, readable dates, 12,000-character cut).

The Durable Object does **not** wire this executor yet: a Worker secret is a project-wide API key,
not the signed-in person, so switching to it before the in-process actor exists would widen a
viewer's permissions. The host adapter (`--features native-http`, the default) and the wasm
`worker::Fetch` seam both compile; tests use `FakeApi` and never open a socket.

The owner comes from headers the Worker sets (the browser cannot be trusted with them):
`x-fullrevenue-ai-user`, `-project`, `-role` (admin/developer/viewer/custom), `-access`
(read_write/read_only/disabled), `-user-name`, `-user-email`, `-project-name`. The first request
stores them; a later request naming another user or project gets `403`. Without headers (local
dev), the object uses `local-user`/`local-project`, a developer in a read-write project.

## Tests and gates

```sh
cargo test -p fr-assistant                                   # 192 tests, no network/model/workerd
cargo check -p fr-assistant --target wasm32-unknown-unknown  # the DO + adapters compile
cargo fmt -p fr-assistant -- --check
cargo clippy -p fr-assistant --all-targets -- -D warnings
cd crates/fr-api-worker && worker-build --release
```

| Area | Cases |
|---|---|
| chat (integration) | text turn persists both sides + usage; read tool → result → answer; write → approval card → approve runs once → answer; replay refused; deny never runs; per-minute refusal; daily cap refusal with no model call; a refused turn leaves the approval pending; disabled project / no model refuse before writing; viewer gets read tools and the viewer prompt; model override; **the whole demo flow** with `DemoTransport`/`DemoExecutor`; partial answer saved after a mid-stream timeout |
| store | append/history order, transcript, first-owner-wins, usage per day/subject, minute counting, decide-once approvals |
| sql | schema (6 tables), every binding/decoder round trip, bad types/JSON/status are named errors, minute bump, the pending-only claim |
| turn | text/tool/multi-step/8-step/stop/timeout/malformed/unknown tool/bad args/caps/compaction/new messages |
| http_tools | every read and write request shape (method/path/query/body), project scoping and `../` injection, API error wording, date parsing, redaction, write approval/deny through `run_turn` |
| access | disabled, read-only, viewer, custom role, admin/developer, tool filtering |
| fake | read/grant/fail scripts, demo executor, grant/customer parsing |
| wire | every chunk's exact JSON, SSE headers, `[DONE]`, coalescing |
| prompt, caps, sse, dialect, providers, history, transport, native | as before |

What still needs **workerd** in CI (not covered by `cargo test`): the WebSocket handshake and
hibernation rehydration, `SqlStorage::exec` against the real SQLite, `Response::from_body` +
headers, the Worker's `/agents/assistant/{id}` dispatch and header injection, and the `AI`
binding transport. This block ran a manual `wrangler dev` smoke test (below) that exercised the
socket, SQLite, both SSE routes and the approval flow; making that a CI test is a later step.

## Gaps

1. **Auth and ownership at the Worker route.** The DO trusts `x-fullrevenue-ai-*`; the Worker must
   authenticate the dashboard session, check conversation ownership and same-origin (Origin and
   `Sec-Fetch-Site`), then set those headers and strip any the browser sent. Today a direct route
   to the DO would let a client choose its own user/project. README/route wiring only.
2. **Approval HMAC.** No signature over the approval id/tool call/input, so the DO cannot prove a
   decision came from the card it issued. Add the HMAC keyed from
   `FULLREVENUE_ENCRYPTION_KEY`/the signing key and verify it on `/approve`; the once-only claim is
   already here.
3. **The real tools at runtime.** `HttpToolExecutor` and the 33-tool catalog are ready but the
   Durable Object still offers only the demo catalog. Wiring them needs an in-process or
   actor-scoped auth path: a project API key from the Worker's vars would let a viewer write,
   which the TypeScript avoids with `ASSISTANT_CTX`. The wasm adapter's `from_env` also needs the
   Worker's `env` bindings plumbed in (`std::env` is empty in a Worker).
4. **Audit.** The v2 middleware has no assistant-actor header, so writes are audited as the
   signed-in API key, not actor `assistant` ("on behalf of <email>"). Add the in-process actor (or
   a signed header the API verifies) before calling these writes from a Worker.
5. **Live SSE.** `/chat` buffers the events; the socket streams. A true streaming SSE response
   needs a spawned stream in the DO and is only worth adding if a client needs SSE on Cloud.
6. **Resumable streams.** The client gets the stored history on reconnect but not the bytes of an
   answer in flight; store coalesced chunks with a cursor to replay them.
7. **Attachments and mentions.** Images, `.storekit` summaries and `@customer`/`@offering`/`@chart`
   context are not ported (the CLI/API side has no `ai_files` table yet).
8. **Conversation rows.** Titles, ownership for the history rail, rename/delete/search live in
   the main database (D1 for the Rust Worker); the DO owns only one conversation's rows.
9. **Schema versioning.** `CREATE TABLE IF NOT EXISTS` has no forward-only migration step; add a
   `_sql_schema_migrations` table before the first production deploy changes a column.
10. **Observability and alarms.** No spans, token metrics or idle alarm to summarise/trim history;
    deletion on project deletion is the Worker's job.

## Local proof

`crates/fr-api-worker/wrangler.toml` carries the binding and the `new_sqlite_classes` migration.
From `crates/fr-api-worker`, with `FULLREVENUE_ASSISTANT_FAKE=1` in `wrangler.local.toml`:

```sh
worker-build --release
/tmp/opencode/wrangler-run/node_modules/.bin/wrangler dev \
  --config wrangler.local.toml --port 8799 --ip 127.0.0.1 \
  --persist-to /tmp/opencode/fr-assistant-state
```

```sh
curl -sN -X POST http://127.0.0.1:8799/agents/assistant/demo/chat \
  -H 'content-type: application/json' -d '{"message":"grant pro to alex"}'
# data: {"type":"tool-approval-request","approvalId":"appr_call_…","toolCallId":"call_…"}
curl -s http://127.0.0.1:8799/agents/assistant/demo/approvals
curl -sN -X POST http://127.0.0.1:8799/agents/assistant/demo/approve \
  -H 'content-type: application/json' -d '{"approvalId":"appr_call_…","approved":true}'
curl -s http://127.0.0.1:8799/agents/assistant/demo/usage
```

A WebSocket client gets `ready`, then the same chunks as JSON frames. Observed in the smoke run
(2026-11-30, wrangler 4.169.1, `FULLREVENUE_ASSISTANT_FAKE=1`):

```text
POST /chat {"message":"grant pro to alex"}
  start, start-step, text-delta("I'll look that up."), tool-input-*,
  tool-approval-request(appr_call_1_grant_customer_entitlement), finish-step,
  finish(tool-calls), [DONE]
POST /approve {"approvalId":"appr_call_1_grant_customer_entitlement","approved":true}
  tool-input-*, tool-output-available, start-step, text-delta("Done. …"), finish-step,
  finish(stop), [DONE]
POST /approve (same id again)        → 409 "That change was already answered."
GET  /usage                          → turns 2, tokens 270, minute 2/20
GET  /messages                       → user question, "I'll look that up.", "Done. …"
WS   {"type":"chat","message":"how is MRR?"}
  ready, start, start-step, text, tool-input-available, tool-output-available,
  finish-step, start-step, text-delta("MRR is $1,234 …"), finish-step, finish(stop)
```

## Measurements

Spike S2 (2026-11-30, Rust 1.95.0, `worker-build 0.9.0`) added **+115 KB gzip** for the Durable
Object. The turn loop and DO wiring add `futures` (stream traits), `regex` (already in `fr-api`)
and no other runtime dependency. With the wiring linked in, `worker-build --release` on this branch
produced **6,865,049 bytes raw / 2,448,692 gzip** (`index.js` 32.9 KB), about **+131 KB gzip** over
the 6,500,427 / 2,317,205 snapshot taken before this block (the branch also carries unrelated
growth). A production split (API Worker + assistant Worker) keeps this crate out of the SDK path.

## Notes for the port

- `worker::State::accept_web_socket` is spelled without the second underscore in 0.9.0 even though
  its doc comment says `acceptWebSocket`.
- `Stub::fetch_with_request` returns a `!Send` future. An axum `Handler` requires `Send`, so the
  `/agents/assistant/{id}` route lives in the Worker's `fetch` entrypoint, not in `fr-api`'s
  router.
- Building on the host needs `wasm-bindgen` as a direct dependency: the derive macro generated by
  `#[durable_object]` emits `wasm_bindgen::…` paths, not `::worker::wasm_bindgen`.
- `worker::Ai::run_bytes` is the only streaming Workers AI entry point in 0.9; with
  `stream: true` it returns the binding's `ReadableStream`, read by the same SSE decoder.
- The host `ByteStream` is `Send` and the wasm one is not; the alias is selected by target.
- `SqlStorage` is created per call (`state.storage().sql()`); it is a handle to the same database,
  so `SqliteStore` can own one for the duration of a request.