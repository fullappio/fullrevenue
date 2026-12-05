# Open functional gaps

Every block reports what it ported and what it left. This file is the consolidated list, so a gap
cannot disappear with a session. Route registration is tracked separately (`PROBE.md`,
`GAPS.md`); an entry here is a route that exists but does less than the TypeScript.

Rows 16–25 come from an audit of every "not ported" note in `crates/` against the current code
(2026-12-04): the cutover sweep (621/621 responses) proved shapes and routes, not these behaviours.
Rows marked **P0** block the production cutover.

Status meanings: **open** (the Rust answer differs from TypeScript for a reachable case),
**partial** (a guard or a read path exists, the action does not), **accepted** (decided, documented).

| # | Area | Gap | Impact | Next step |
|---:|---|---|---|---|
| 14 | Accepted | Pagefind and DataFast (third-party JS). SAML is ported (`evidence/platform.md`) | — | Accepted |

Closed 2026-12-05 (`evidence/platform.md`): rows 1 (Customer Center translations), 3 (Parquet, resumable runs), 4 (v2 audit layer), 5 (forward transport: no redirects, 10 s), 11 (archive >1000 keys, streamed tar), 12 (hostname by id, GCS token cache), 27 (SAML in Rust), and the FullRevenue licence key (`fullrevenue-license`).

Closed 2026-12-05 (`evidence/revenue.md`, `evidence/ticks.md`): rows 15 (Roku receipts and the small receipt differences), 22 (every tick job), 23 (commission tiers, tax, Stripe re-price, promotional chain), 26 (upstream #146 and #167); row 13 accepted as an operational limit (`docs/d1-size-limit.md`). Native SQLite now applies every migration file once (`d1_migrations`).

Closed 2026-12-05 (`evidence/rest.md`): rows 2 (onboarding journeys, sender `no-reply@<instance domain>`), 9 (assistant tools and immediate approve on the Worker too), 24 (paywall and funnel AI generation, Workers AI on the Worker), 25 (background customer counts, recovery email from Stripe). Every gap of the TypeScript server is ported; only row 14 (accepted third-party scripts) remains.

## How this list is kept honest

Each crate's block report is committed in `EVIDENCE.md`; a gap that changes behaviour is repeated
here with the route it affects. When a gap closes, the row moves to `EVIDENCE.md`'s block entry and
is deleted here. `PROBE.md` proves registration; this table tracks fidelity.