# Platform rows: evidence

Branch `t3/platform-parity-features`. Reference: `apps/server/src` and `ee/server` (TypeScript).
No schema file was added (0004 was not needed: the SAML replay table `ee_saml_assertions` and the
export run `progress` column already exist).

Gates and the Worker size are recorded at the end of this file.

## Row 27: SAML (closed)

Service provider in pure Rust (`roxmltree` for parsing, `rsa`/`sha2` for signatures, no C), built for
wasm32.

- XML-DSig, enveloped signatures, exclusive c14n with and without comments:
  `crates/fr-ee/src/sso/xmldsig.rs:389` (`verify_enveloped`). The signature is found by the
  reference URI of the element being verified, never by position. A second `Signature`, a
  `Reference` to another id, a duplicated id and a missing or foreign transform are all refused,
  which covers the signature-wrapping shapes.
- SAML core: `crates/fr-ee/src/sso/saml.rs`.
  - `authn_request_xml` (:121) builds the AuthnRequest for the redirect binding
    (deflate + base64 + `RelayState`).
  - `metadata_xml` (:167) gives the SP metadata.
  - `verify_response` (:367) checks:
    - the signature, on the Response or the Assertion;
    - the issuer;
    - `Destination` and `SubjectConfirmationData@Recipient` against the ACS URL;
    - `InResponseTo`;
    - `NotBefore` and `NotOnOrAfter`, with one minute of skew;
    - `AudienceRestriction`.
  - Attribute mapping: email, first and last name and groups, through the connection's map, with
    the TypeScript's fallbacks.
- Routes in `crates/fr-api/src/sso.rs`:
  - metadata: :1606;
  - start (:1645): redirect to the IdP; sets the `fr_sso` bind cookie, which carries the request
    id;
  - ACS POST (:1702 / :1715): verify, then replay check, then sign-in or JIT provisioning exactly
    as for OIDC.
- Replay protection: `crates/fr-db/src/ee_sso.rs:457` (`insert_saml_assertion`, which uses
  `on conflict do nothing returning`). A second post of the same assertion id is refused until it
  expires.
- Tests:
  - `crates/fr-ee/tests/saml.rs`: 15 tests. They use an IdP key and a self-signed certificate
    generated in the test (`crates/fr-ee/tests/saml_idp/mod.rs`), plus third-party signed
    fixtures under `crates/fr-ee/tests/fixtures/saml/` (sourced in its `NOTICE.md`).
    - Signatures: `verifies_signatures_made_by_simplesamlphp`,
      `a_changed_character_in_a_fixture_breaks_its_digest`, `a_signed_response_signs_the_person_in`,
      `tampered_content_and_signatures_are_refused`,
      `a_signature_by_another_key_or_no_signature_is_refused`.
    - Wrapping: `the_simplesamlphp_wrapping_attack_is_refused`, `signature_wrapping_is_refused`.
    - Checks: `time_conditions_allow_a_minute_of_skew`,
      `audience_recipient_issuer_destination_and_status_are_checked`,
      `dtds_and_encrypted_assertions_are_refused`, `idp_initiated_responses_carry_no_in_response_to`,
      `the_response_in_response_to_is_read_before_any_check`.
    - Mapping and SP documents: `attributes_map_like_the_typescript`,
      `the_start_url_carries_a_deflated_authn_request`, `the_metadata_names_the_entity_and_the_acs`.
  - `crates/fr-api/tests/sso.rs`: `saml_connections_are_managed_and_serve_their_metadata`, and
    `saml_sign_in_verifies_the_assertion_and_is_single_use` (start, then ACS sign-in, then a replay
    refused).
- The earlier note "SAML accepted but not verified" (row 14 context) is obsolete.

## Row 3: data exports (closed, commission overlap noted)

- Parquet: `crates/fr-api/src/parquet.rs:273` (`to_parquet`).
  - The Thrift compact encoding is hand-written: data page v1, PLAIN values, RLE/bit-packed
    definition levels for optional columns, UNCOMPRESSED.
  - It adds no runtime dependency, so the Worker size is unchanged. The `parquet` crate is a
    dev-dependency only.
  - Tests: 3 tests in that module read the files back with the `parquet` crate
    (`a_reader_gets_back_every_value_type_and_null`, `an_empty_table_is_a_valid_file_with_its_columns`,
    `values_of_another_type_are_coerced_like_the_typescript`).
- Resumable runs: `crates/fr-api/src/data_exports.rs:4054` (`work_run`).
  - It resumes from `run.progress` (`{table, cursor:{t,id}, part}`) and `run.files`.
  - In split mode it reads `part_rows` at a time.
  - After each file it checks the time budget (`DataExportOptions::budget_ms`, default 20 s, with
    an injected clock). Once over budget it saves its progress (:4105) and requeues the run
    (:4112), so the next tick continues.
  - Test: `crates/fr-api/tests/data_export_runs.rs`. A stepping clock forces a requeue after every
    file. The run finishes over several ticks, and its Parquet parts match one uninterrupted run.
- Tables in single-file CSV mode still finish within one tick: only split mode resumes mid-table,
  as in the TypeScript.
- Commission per-app rates come from `services/commission.ts`, which another agent is porting.
  Nothing here depends on it or duplicates it. The export reads the rates once that port lands.

## Row 4: v2 audit middleware (closed)

- `crates/fr-api/src/v2/audit.rs`:
  - `parse_write` (:133) is the per-route action map, a port of `parseWrite`.
  - `audit_writes` (:304) is the axum layer. It runs after the handler and only for writes that
    answered < 300.
  - A creation is named by the answer's `id` or `code`.
  - The actor (`audit_actor`, :251) is the session user, the API key or the assistant, whose
    `actor_type` is `"assistant"` and which carries its conversation id.
- The layer is mounted in `crates/fr-api/src/lib.rs:235`, before the live and move gates.
- Tests:
  - unit: `writes_map_to_the_typescript_actions`;
  - integration: `crates/fr-api/src/settings.rs` (the audit test reads the recorded rows by
    action).

## Row 5: store forwards (closed)

- Forwards guarded by the outbound check do not follow redirects; a 3xx is recorded as the status.
  Every forward gives up after 10 s.
  - Shared code: `crates/fr-api/src/store_forward.rs:23`, :115, :141.
  - Native: `crates/fr-api-node/src/gateways.rs`.
  - Worker: `crates/fr-api-worker/src/gateways.rs:259` (`RequestRedirect::Error` is mapped to the
    3xx status) and :269 (10 s `Delay` race).
- Tests: the forward cases in `crates/fr-api/tests/{apple,google}_notifications.rs` and
  `paddle_webhooks.rs` (`forward_common`).

## Row 1: Customer Center translations (closed)

- `scripts/rust/gen-cc-translations.mjs` generates `crates/fr-db/src/cc_translations.json` from the
  TypeScript table.
- The table is embedded with `include_str!` in `crates/fr-db/src/lifecycle.rs:1220`.
- Test: `translates_default_texts_keeps_custom_texts_and_lets_translations_and_custom_strings_win`
  (:5100).

## Row 9: AI assistant (closed on native; Worker notes below)

- In-process tool executor:
  - `crates/fr-api/src/v2/assistant.rs:1443` (`InProcessApi`). Tools call the same router in
    process (tower `oneshot`).
  - Cookie and authorization headers are stripped. The `x-fullrevenue-in-process` header carries
    a per-process secret with the project and user (`crates/fr-api/src/v2.rs:391`, verified at
    :190 with a constant-time compare).
  - An `AssistantActor` extension makes the audit layer record `actor_type: "assistant"`.
  - `executor_for` (:1537) replaces the HTTP loopback. An injected test executor still wins.
- Insights read tools:
  - `crates/fr-api/src/v2/insights.rs:844` (`ask_with_tools`) ports `generate.ts`: at most 6
    steps, with the read tools (`runtime.tools` where `!write`) offered for the first 3 only.
  - The actor is the caller with the conversation id `insights:<week>`.
  - The JSON repair retry keeps the no-tools `ask`.
- Images as images:
  - `crates/fr-assistant/src/parts.rs` (`ModelInputs`, `transcript_with` at :77): image file parts
    of the last 3 messages become `ImagePart`s.
  - `crates/fr-assistant/src/providers.rs`: OpenAI-compatible `image_url` data URLs (:385) and
    Anthropic base64 `image` blocks (:506). Workers AI, which takes no images, gets the screenshot
    named in text.
  - Test: `user_images_are_sent_as_images`.
- Mentions resolved: `mention_contexts` (:1596) looks up each mentioned customer, chart (with its
  view parameters) or offering (`expand=package.product`) through the executor. The compacted
  result replaces the bare id/label listing in the transcript.
- `/approve` runs the tool at once: `approve_answer` (:2147) runs the approved call through
  `executor_for` and applies `ToolOutputAvailable` or `ToolOutputError` (:2236) to the stored
  message before saving.
- Worker: chat and approve run in the assistant Durable Object, which has its own loop. The
  immediate run and the in-process executor are on the native/router path. Moving the same loop
  into the Durable Object is follow-up work.

## Row 11: archive storage (closed)

- The S3/R2 fake lists in pages of 1000 keys (`crates/fr-stores/src/archive.rs:650`). The new test
  (:812) deletes 2345 keys across three pages.
- The tar download is streamed: `crates/fr-api/src/exports.rs:1113` (`download_answer`) reads the
  manifest first, then answers `Body::from_stream(tar_stream(...))` (:1242). One entry is read at a
  time, and a failure mid-stream ends the body.
- Tests (`store_tests` in `exports.rs`): `the_streamed_tar_is_exactly_the_in_memory_tar` and
  `a_store_failure_mid_stream_ends_it_with_an_error`.

## Row 12: hostnames and GCS (closed)

- Hostname verify by id: `crates/fr-api/src/cloudflare.rs:193` (`get_custom_hostname_by_id`), used
  by `crates/fr-api/src/web_domain.rs`.
  - Test: `get_by_id_is_one_call_and_a_removed_hostname_is_a_404` (:540).
- GCS token cache: `crates/fr-stores/src/http/oauth.rs:274` (`GoogleServiceAccount` with an
  `ExpiringCache`). Data exports reuse it (`crates/fr-api/src/data_exports.rs:1695`).

## Enterprise licence (closed earlier)

- `crates/fr-ee/src/bin/fullrevenue-license.rs` and `crates/fr-ee/src/license.rs` (commit 146e5ccf).

## Gates (2026-12-05, one run at the end)

- `cargo fmt --all --check`: passes.
- `cargo clippy -j 8 --workspace --all-targets -- -D warnings`: passes.
- `cargo test -j 8 --workspace --no-fail-fast`: 1939 passed, 0 failed, in 136 test binaries.
  `crates/fr-api/tests/sqlite_insights.rs` changed: it pinned "insights never offer a tool". It now
  checks what `generate.ts` does: read tools are offered, and never a write tool.
- `cargo check -p fr-api-worker -p fr-api -p fr-db --target wasm32-unknown-unknown`: passes.
- `worker-build --release`: builds. **The size budget fails, and it already failed before this
  work.**

  | Build | gzip -9 (bytes) | raw (bytes) |
  |---|---|---|
  | this branch | 8,564,805 | 24,412,475 |
  | baseline 3c4d3d94, before these rows | 8,398,826 | 23,918,752 |
  | budget | 6,291,456 | |

  - These rows add 165,979 bytes gzip (+2 %).
  - worker-build 0.9 writes `build/index_bg.wasm` (not `build/worker/*.wasm`) and warns that
    `strip = true` hides the target features from wasm-opt.
  - The overrun is pre-existing and belongs to whoever owns the Worker size. It is not fixed here.
